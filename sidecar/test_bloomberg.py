import json
import socket
import threading
import unittest

from bloomberg import SidecarServer, json_value


class FakeSessions:
    def __init__(self):
        self.requests = []

    def bdp(self, request):
        self.requests.append(request)
        return 12.5


class SidecarProtocolTests(unittest.TestCase):
    def test_json_value_converts_scalars_and_collections(self):
        self.assertEqual(json_value(12.5), 12.5)
        self.assertEqual(json_value([1, "x"]), [1, "x"])

    def test_server_forwards_source_and_overrides(self):
        sessions = FakeSessions()
        server = SidecarServer(("127.0.0.1", 0), sessions)
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            with socket.create_connection(server.server_address, timeout=2) as connection:
                connection.sendall(
                    b'{"source":"bpipe","symbol":"IBM US Equity",'
                    b'"field":"PX_LAST","overrides":["PricingSource","X"]}\n'
                )
                response = connection.makefile("rb").readline()
            self.assertEqual(json.loads(response), {"ok": True, "value": 12.5})
            self.assertEqual(
                sessions.requests,
                [
                    {
                        "source": "bpipe",
                        "symbol": "IBM US Equity",
                        "field": "PX_LAST",
                        "overrides": ["PricingSource", "X"],
                    }
                ],
            )
        finally:
            server.shutdown()
            server.server_close()
            worker.join(timeout=2)


if __name__ == "__main__":
    unittest.main()
