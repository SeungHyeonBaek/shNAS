import unittest
from r205_renderer_resource_rollout import resolved_bytes
class Tests(unittest.TestCase):
    def test_integer_bytes(self):self.assertEqual(resolved_bytes(2147483648),2147483648)
    def test_digit_string_bytes(self):self.assertEqual(resolved_bytes('2147483648'),2147483648)
    def test_different_size_stays_different(self):self.assertNotEqual(resolved_bytes('2000000000'),2147483648)
    def test_zero_stays_zero(self):self.assertEqual(resolved_bytes('0'),0)
    def test_invalid_forms_fail_closed(self):
        for value in [True,False,None,-1,2.0,'2g','2147483648.0',' 2147483648','-1','+1','2e9',{},[], '']:
            with self.subTest(value=value),self.assertRaises(ValueError):resolved_bytes(value)
    def test_unicode_digits_are_rejected(self):
        with self.assertRaises(ValueError):resolved_bytes('１２３')
if __name__=='__main__':unittest.main()
