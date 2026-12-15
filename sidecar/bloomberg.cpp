#include <blpapi_element.h>
#include <blpapi_event.h>
#include <blpapi_message.h>
#include <blpapi_name.h>
#include <blpapi_request.h>
#include <blpapi_service.h>
#include <blpapi_session.h>
#include <blpapi_sessionoptions.h>
#include <blpapi_tlsoptions.h>
#include <blpapi_types.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <limits>
#include <memory>
#include <sstream>
#include <stdexcept>
#include <string>
#include <thread>
#include <utility>
#include <vector>

#ifdef _WIN32
#include <winsock2.h>
#include <ws2tcpip.h>
using Socket = SOCKET;
constexpr Socket kInvalidSocket = INVALID_SOCKET;
#else
#include <arpa/inet.h>
#include <netinet/in.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <unistd.h>
using Socket = int;
constexpr Socket kInvalidSocket = -1;
#endif

namespace {

using BloombergLP::blpapi::DataType;
using BloombergLP::blpapi::Element;
using BloombergLP::blpapi::Event;
using BloombergLP::blpapi::Message;
using BloombergLP::blpapi::MessageIterator;
using BloombergLP::blpapi::Name;
using BloombergLP::blpapi::Request;
using BloombergLP::blpapi::Service;
using BloombergLP::blpapi::Session;
using BloombergLP::blpapi::SessionOptions;
using BloombergLP::blpapi::TlsOptions;

constexpr std::uint32_t kMaxFrameField = 1U << 20;
constexpr std::uint32_t kMaxOverrides = 256;
constexpr auto kRequestTimeout = std::chrono::seconds(30);

struct RequestData {
    bool bpipe = false;
    std::string symbol;
    std::string field;
    std::vector<std::pair<std::string, std::string>> overrides;
};

struct Scalar {
    std::uint8_t type = 3;
    std::string value;
};

std::string envOr(const char* name, const char* fallback)
{
    const char* value = std::getenv(name);
    return value == nullptr ? fallback : value;
}

std::uint16_t envPort(const char* name, std::uint16_t fallback)
{
    const char* value = std::getenv(name);
    if (value == nullptr || *value == '\0') {
        return fallback;
    }
    const auto parsed = std::stoul(value);
    if (parsed > std::numeric_limits<std::uint16_t>::max()) {
        throw std::runtime_error(std::string("invalid port in ") + name);
    }
    return static_cast<std::uint16_t>(parsed);
}

void closeSocket(Socket socket)
{
    if (socket == kInvalidSocket) {
        return;
    }
#ifdef _WIN32
    closesocket(socket);
#else
    close(socket);
#endif
}

bool recvExact(Socket socket, void* data, std::size_t length)
{
    auto* bytes = static_cast<char*>(data);
    std::size_t received = 0;
    while (received < length) {
#ifdef _WIN32
        const int count = recv(socket, bytes + received,
                static_cast<int>(std::min<std::size_t>(
                        length - received, std::numeric_limits<int>::max())),
                0);
#else
        const auto count = recv(socket, bytes + received, length - received, 0);
#endif
        if (count <= 0) {
            return false;
        }
        received += static_cast<std::size_t>(count);
    }
    return true;
}

bool sendExact(Socket socket, const void* data, std::size_t length)
{
    const auto* bytes = static_cast<const char*>(data);
    std::size_t sent = 0;
    while (sent < length) {
#ifdef _WIN32
        const int count = send(socket, bytes + sent,
                static_cast<int>(std::min<std::size_t>(
                        length - sent, std::numeric_limits<int>::max())),
                0);
#else
        int flags = 0;
#ifdef MSG_NOSIGNAL
        flags = MSG_NOSIGNAL;
#endif
        const auto count = send(socket, bytes + sent, length - sent, flags);
#endif
        if (count <= 0) {
            return false;
        }
        sent += static_cast<std::size_t>(count);
    }
    return true;
}

bool readU32(Socket socket, std::uint32_t* value)
{
    std::uint32_t networkValue = 0;
    if (!recvExact(socket, &networkValue, sizeof(networkValue))) {
        return false;
    }
    *value = ntohl(networkValue);
    return true;
}

bool writeU32(Socket socket, std::uint32_t value)
{
    const auto networkValue = htonl(value);
    return sendExact(socket, &networkValue, sizeof(networkValue));
}

bool readString(Socket socket, std::string* value, std::size_t* frameSize)
{
    std::uint32_t length = 0;
    if (!readU32(socket, &length) || length > kMaxFrameField
            || (frameSize != nullptr
                    && *frameSize + sizeof(length) + length > kMaxFrameField)) {
        return false;
    }
    if (frameSize != nullptr) {
        *frameSize += sizeof(length) + length;
    }
    value->resize(length);
    return length == 0 || recvExact(socket, &(*value)[0], length);
}

bool writeString(Socket socket, const std::string& value)
{
    if (value.size() > kMaxFrameField) {
        return false;
    }
    return writeU32(socket, static_cast<std::uint32_t>(value.size()))
            && (value.empty() || sendExact(socket, value.data(), value.size()));
}

bool readRequest(Socket socket, RequestData* request)
{
    char magic[4];
    std::uint8_t source = 0;
    std::uint32_t count = 0;
    std::size_t frameSize = sizeof(magic) + sizeof(source);
    if (!recvExact(socket, magic, sizeof(magic))
            || std::memcmp(magic, "RBDP", sizeof(magic)) != 0
            || !recvExact(socket, &source, sizeof(source))
            || source > 1
            || !readString(socket, &request->symbol, &frameSize)
            || !readString(socket, &request->field, &frameSize)
            || !readU32(socket, &count)
            || count > kMaxOverrides) {
        return false;
    }
    frameSize += sizeof(count);
    if (frameSize > kMaxFrameField) {
        return false;
    }
    request->bpipe = source == 1;
    request->overrides.reserve(count);
    for (std::uint32_t i = 0; i < count; ++i) {
        std::string name;
        std::string value;
        if (!readString(socket, &name, &frameSize)
                || !readString(socket, &value, &frameSize)) {
            return false;
        }
        request->overrides.emplace_back(std::move(name), std::move(value));
    }
    return !request->symbol.empty() && !request->field.empty();
}

bool writeError(Socket socket, const std::string& error)
{
    const std::uint8_t status = 1;
    return sendExact(socket, "RBRP", 4)
            && sendExact(socket, &status, sizeof(status))
            && writeString(socket, error.substr(0, kMaxFrameField));
}

bool writeValue(Socket socket, const Scalar& value)
{
    const std::uint8_t status = 0;
    return sendExact(socket, "RBRP", 4)
            && sendExact(socket, &status, sizeof(status))
            && sendExact(socket, &value.type, sizeof(value.type))
            && writeString(socket, value.value);
}

std::string elementString(const Element& element, const char* name)
{
    return element.getElement(Name(name)).getValueAsString();
}

class BloombergSessions {
public:
    Scalar bdp(const RequestData& request)
    {
        auto& current = session(request.bpipe);
        auto service = current.getService("//blp/refdata");
        auto apiRequest = service.createRequest("ReferenceDataRequest");
        apiRequest.getElement(Name("securities")).appendValue(request.symbol.c_str());
        apiRequest.getElement(Name("fields")).appendValue(request.field.c_str());
        auto overrides = apiRequest.getElement(Name("overrides"));
        for (const auto& pair : request.overrides) {
            auto overrideElement = overrides.appendElement();
            overrideElement.setElement(Name("fieldId"), pair.first.c_str());
            overrideElement.setElement(Name("value"), pair.second.c_str());
        }

        current.sendRequest(apiRequest);
        const auto deadline = std::chrono::steady_clock::now() + kRequestTimeout;
        while (std::chrono::steady_clock::now() < deadline) {
            auto event = current.nextEvent(1000);
            if (event.eventType() == Event::REQUEST_STATUS) {
                for (MessageIterator iterator(event); iterator.next();) {
                    auto message = iterator.message();
                    if (message.hasElement(Name("reason"))) {
                        const auto reason = message.getElement(Name("reason"));
                        if (reason.hasElement(Name("description"))) {
                            throw std::runtime_error(
                                    reason.getElementAsString(Name("description")));
                        }
                        throw std::runtime_error("Bloomberg request failed");
                    }
                }
            }
            if (event.eventType() != Event::PARTIAL_RESPONSE
                    && event.eventType() != Event::RESPONSE) {
                continue;
            }
            for (MessageIterator iterator(event); iterator.next();) {
                auto message = iterator.message();
                if (message.hasElement(Name("responseError"))) {
                    throw std::runtime_error(elementString(
                            message.getElement(Name("responseError")), "message"));
                }
                if (!message.hasElement(Name("securityData"))) {
                    continue;
                }
                auto securities = message.getElement(Name("securityData"));
                for (std::size_t index = 0; index < securities.numValues(); ++index) {
                    auto security = securities.getValueAsElement(index);
                    if (security.hasElement(Name("securityError"))) {
                        throw std::runtime_error(elementString(
                                security.getElement(Name("securityError")), "message"));
                    }
                    if (security.hasElement(Name("fieldExceptions"))) {
                        auto exceptions = security.getElement(Name("fieldExceptions"));
                        for (std::size_t exceptionIndex = 0;
                                exceptionIndex < exceptions.numValues();
                                ++exceptionIndex) {
                            auto fieldException =
                                    exceptions.getValueAsElement(exceptionIndex);
                            if (fieldException.getElementAsString(Name("fieldId"))
                                    == request.field) {
                                throw std::runtime_error(elementString(
                                        fieldException.getElement(Name("errorInfo")), "message"));
                            }
                        }
                    }
                    auto data = security.getElement(Name("fieldData"));
                    const Name fieldName(request.field.c_str());
                    if (!data.hasElement(fieldName)) {
                        throw std::runtime_error(
                                "Bloomberg response did not contain field " + request.field);
                    }
                    return scalar(data.getElement(fieldName));
                }
            }
        }
        throw std::runtime_error("Bloomberg request timed out");
    }

    void close()
    {
        for (auto& current : sessions_) {
            if (current) {
                current->stop();
                current.reset();
            }
        }
    }

private:
    Session& session(bool bpipe)
    {
        const std::size_t index = bpipe ? 1 : 0;
        if (sessions_[index]) {
            return *sessions_[index];
        }

        SessionOptions options;
        if (bpipe) {
            const auto host = envOr("RELENA_BPIPE_HOST", "");
            if (host.empty()) {
                throw std::runtime_error("B-PIPE host is not configured");
            }
            options.setClientMode(SessionOptions::SAPI);
            options.setServerHost(host.c_str());
            options.setServerPort(envPort("RELENA_BPIPE_PORT", 8194));

            const auto credentials =
                    envOr("RELENA_BPIPE_TLS_CLIENT_CREDENTIALS", "");
            const auto trustMaterial = envOr("RELENA_BPIPE_TLS_TRUST_MATERIAL", "");
            if (credentials.empty() != trustMaterial.empty()) {
                throw std::runtime_error(
                        "B-PIPE TLS requires both client credentials and trust material");
            }
            if (!credentials.empty()) {
                const auto password = envOr(
                        "RELENA_BPIPE_TLS_CLIENT_CREDENTIALS_PASSWORD", "");
                options.setTlsOptions(TlsOptions::createFromFiles(
                        credentials.c_str(), password.c_str(), trustMaterial.c_str()));
            }
            const auto auth = envOr("RELENA_BPIPE_AUTH_OPTIONS", "");
            if (!auth.empty()) {
                options.setAuthenticationOptions(auth.c_str());
            }
        } else {
            const auto host = envOr("RELENA_DESKTOP_HOST", "127.0.0.1");
            options.setClientMode(SessionOptions::DAPI);
            options.setServerHost(host.c_str());
            options.setServerPort(envPort("RELENA_DESKTOP_PORT", 8194));
        }

        options.setConnectTimeout(5000);
        auto candidate = std::make_unique<Session>(options);
        if (!candidate->start()) {
            throw std::runtime_error(
                    std::string("could not start Bloomberg ")
                    + (bpipe ? "B-PIPE" : "Desktop API") + " session");
        }
        if (!candidate->openService("//blp/refdata")) {
            candidate->stop();
            throw std::runtime_error("could not open Bloomberg //blp/refdata service");
        }
        sessions_[index] = std::move(candidate);
        return *sessions_[index];
    }

    static Scalar scalar(const Element& element)
    {
        if (element.isNull()) {
            return Scalar{2, ""};
        }
        const auto type = element.datatype();
        if (type == DataType::BOOL) {
            return Scalar{1, element.getValueAsBool() ? "true" : "false"};
        }
        if (type == DataType::BYTE || type == DataType::INT32
                || type == DataType::INT64 || type == DataType::FLOAT32
                || type == DataType::FLOAT64) {
            return Scalar{0, element.getValueAsString()};
        }
        if (type == DataType::DATE || type == DataType::TIME
                || type == DataType::DATETIME) {
            return Scalar{3, element.getValueAsString()};
        }
        if (type == DataType::STRING || type == DataType::ENUMERATION) {
            return Scalar{3, element.getValueAsString()};
        }
        throw std::runtime_error("Bloomberg returned a non-scalar field value");
    }

    std::unique_ptr<Session> sessions_[2];
};

void handleClient(Socket client, BloombergSessions& sessions)
{
    try {
        RequestData request;
        if (!readRequest(client, &request)) {
            writeError(client, "invalid Bloomberg sidecar request frame");
            return;
        }
        writeValue(client, sessions.bdp(request));
    } catch (const std::exception& error) {
        writeError(client, error.what());
    }
}

std::uint16_t listenPort(int argc, char** argv)
{
    if (argc == 2 && std::string(argv[1]) == "--version") {
        std::cout << "Relena Bloomberg sidecar 1\n";
        std::exit(0);
    }
    if (argc == 3 && std::string(argv[1]) == "--port") {
        const auto parsed = std::stoul(argv[2]);
        if (parsed > std::numeric_limits<std::uint16_t>::max()) {
            throw std::runtime_error("sidecar port is out of range");
        }
        return static_cast<std::uint16_t>(parsed);
    }
    if (argc != 1) {
        throw std::runtime_error("usage: relena-bloomberg-sidecar [--port PORT|--version]");
    }
    return 19841;
}

} // namespace

int main(int argc, char** argv)
{
    try {
        const auto port = listenPort(argc, argv);
#ifdef _WIN32
        WSADATA winsockData;
        if (WSAStartup(MAKEWORD(2, 2), &winsockData) != 0) {
            throw std::runtime_error("could not initialize Winsock");
        }
#endif
        const Socket listener = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
        if (listener == kInvalidSocket) {
            throw std::runtime_error("could not create sidecar listener socket");
        }
        const int reuse = 1;
        setsockopt(listener, SOL_SOCKET, SO_REUSEADDR,
                reinterpret_cast<const char*>(&reuse), sizeof(reuse));
        sockaddr_in address{};
        address.sin_family = AF_INET;
        address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        address.sin_port = htons(port);
        if (bind(listener, reinterpret_cast<sockaddr*>(&address), sizeof(address)) != 0
                || listen(listener, 8) != 0) {
            closeSocket(listener);
            throw std::runtime_error("could not bind sidecar to loopback");
        }
        sockaddr_in boundAddress{};
#ifdef _WIN32
        int boundAddressLength = sizeof(boundAddress);
#else
        socklen_t boundAddressLength = sizeof(boundAddress);
#endif
        if (getsockname(listener, reinterpret_cast<sockaddr*>(&boundAddress),
                    &boundAddressLength) != 0) {
            closeSocket(listener);
            throw std::runtime_error("could not read sidecar listener address");
        }
        std::cout << "READY " << ntohs(boundAddress.sin_port) << std::endl;

        std::atomic<bool> running{true};
        std::thread parentMonitor([&running]() {
            std::string line;
            while (std::getline(std::cin, line)) {
            }
            running.store(false);
        });

        BloombergSessions sessions;
        while (running.load()) {
            fd_set readSet;
            FD_ZERO(&readSet);
            FD_SET(listener, &readSet);
            timeval timeout{1, 0};
#ifdef _WIN32
            const int ready = select(0, &readSet, nullptr, nullptr, &timeout);
#else
            const int ready = select(listener + 1, &readSet, nullptr, nullptr, &timeout);
#endif
            if (ready <= 0 || !FD_ISSET(listener, &readSet)) {
                continue;
            }
            const Socket client = accept(listener, nullptr, nullptr);
            if (client == kInvalidSocket) {
                continue;
            }
#ifdef SO_NOSIGPIPE
            const int noSigPipe = 1;
            setsockopt(client, SOL_SOCKET, SO_NOSIGPIPE,
                    reinterpret_cast<const char*>(&noSigPipe), sizeof(noSigPipe));
#endif
            handleClient(client, sessions);
            closeSocket(client);
        }
        sessions.close();
        closeSocket(listener);
        parentMonitor.join();
#ifdef _WIN32
        WSACleanup();
#endif
        return 0;
    } catch (const std::exception& error) {
        std::cerr << "Bloomberg sidecar failed: " << error.what() << '\n';
        return 1;
    }
}
