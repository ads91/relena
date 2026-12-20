cmake_minimum_required(VERSION 3.20)
project(relena_bloomberg_sidecar LANGUAGES CXX)

if(POLICY CMP0144)
    cmake_policy(SET CMP0144 NEW)
endif()

set(CMAKE_CXX_STANDARD 14)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

if(NOT DEFINED BLPAPI_ROOT)
    message(FATAL_ERROR "Set BLPAPI_ROOT to the extracted Bloomberg C++ SDK directory")
endif()

find_package(blpapi CONFIG REQUIRED PATHS "${BLPAPI_ROOT}/cmake" NO_DEFAULT_PATH)

add_executable(relena-bloomberg-sidecar bloomberg.cpp)
target_link_libraries(relena-bloomberg-sidecar PRIVATE blpapi)

if(WIN32)
    target_link_libraries(relena-bloomberg-sidecar PRIVATE ws2_32)
    set(BLPAPI_RUNTIME "${BLPAPI_ROOT}/bin/blpapi3_64.dll")
elseif(APPLE)
    set(BLPAPI_RUNTIME "${BLPAPI_ROOT}/Darwin/libblpapi3_64.so")
    set_target_properties(relena-bloomberg-sidecar PROPERTIES
        BUILD_WITH_INSTALL_RPATH TRUE
        INSTALL_RPATH "@loader_path"
    )
elseif(UNIX)
    set(BLPAPI_RUNTIME "${BLPAPI_ROOT}/Linux/libblpapi3_64.so")
endif()

if(MSVC)
    target_compile_options(relena-bloomberg-sidecar PRIVATE /W4)
else()
    target_compile_options(relena-bloomberg-sidecar PRIVATE -Wall -Wextra -Wpedantic)
endif()

if(DEFINED BLPAPI_RUNTIME)
    if(NOT EXISTS "${BLPAPI_RUNTIME}")
        message(FATAL_ERROR "Bloomberg runtime library not found: ${BLPAPI_RUNTIME}")
    endif()
    add_custom_command(TARGET relena-bloomberg-sidecar POST_BUILD
        COMMAND "${CMAKE_COMMAND}" -E copy_if_different
            "${BLPAPI_RUNTIME}" "$<TARGET_FILE_DIR:relena-bloomberg-sidecar>"
    )
    install(FILES "${BLPAPI_RUNTIME}" DESTINATION .)
endif()

install(TARGETS relena-bloomberg-sidecar RUNTIME DESTINATION .)
foreach(notice IN ITEMS License.txt License.openssl License.inteldfp)
    if(EXISTS "${BLPAPI_ROOT}/${notice}")
        install(FILES "${BLPAPI_ROOT}/${notice}" DESTINATION licenses)
    endif()
endforeach()
