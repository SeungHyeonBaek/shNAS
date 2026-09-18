import io,json,unittest
from unittest.mock import patch
from r205_renderer_health import ready,SENTINEL,NoRedirect
class Response(io.BytesIO):
    def __init__(self,body,status=200):super().__init__(body);self.status=status
class Tests(unittest.TestCase):
    def check_body(self,body,status=200):
        with patch('urllib.request.build_opener') as factory:
            factory.return_value.open.return_value=Response(body,status)
            return ready(8090,'synthetic-only')
    def test_expected_contract(self):self.assertTrue(self.check_body(json.dumps({'v':1,'text':SENTINEL,'truncated':False}).encode()))
    def test_liveness_is_insufficient(self):self.assertFalse(self.check_body(b'{"status":"ok"}'))
    def test_error_status_rejected(self):self.assertFalse(self.check_body(b'{"error":"not-found"}',404))
    def test_wrong_text_rejected(self):self.assertFalse(self.check_body(b'{"v":1,"text":"old","truncated":false}'))
    def test_truncation_rejected(self):self.assertFalse(self.check_body(json.dumps({'v':1,'text':SENTINEL,'truncated':True}).encode()))
    def test_oversized_response_rejected(self):self.assertFalse(self.check_body(b' '*4097))
    def test_invalid_json_rejected(self):self.assertFalse(self.check_body(b'invalid'))
    def test_non_object_rejected(self):self.assertFalse(self.check_body(b'[]'))
    def test_bad_configuration_makes_no_request(self):
        with patch('urllib.request.build_opener') as factory:
            for port,secret in [(8090,''),(0,'x'),(65536,'x')]:self.assertFalse(ready(port,secret))
            factory.assert_not_called()
    def test_redirect_is_not_followed(self):self.assertIsNone(NoRedirect().redirect_request(None,None,302,'',{},'https://outside.invalid'))
if __name__=='__main__':unittest.main()
