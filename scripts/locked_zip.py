"""A ZIP file with a password for the tests; Python itself can only read them."""
import struct
import zlib


def locked_zip(files, password):
    """The old encryption of ZIP files, with a password of any bytes. Nothing is compressed."""
    table = [0] * 256
    for at in range(256):
        value = at
        for _ in range(8):
            value = value >> 1 ^ (0xEDB88320 if value & 1 else 0)
        table[at] = value

    def lock(plain):
        keys = [0x12345678, 0x23456789, 0x34567890]

        def turn(byte):
            keys[0] = keys[0] >> 8 ^ table[(keys[0] ^ byte) & 255]
            keys[1] = ((keys[1] + (keys[0] & 255)) * 134775813 + 1) & 0xFFFFFFFF
            keys[2] = keys[2] >> 8 ^ table[(keys[2] ^ keys[1] >> 24) & 255]
        for byte in password:
            turn(byte)
        out = bytearray()
        for byte in plain:
            word = keys[2] & 0xFFFF | 2
            out.append(byte ^ (word * (word ^ 1) >> 8 & 255))
            turn(byte)
        return bytes(out)
    body, index = b'', b''
    for name, content in files.items():
        check, called = zlib.crc32(content), name.encode()
        locked = lock(b'0123456789a' + bytes([check >> 24]) + content)
        same = struct.pack('<HHHHIIIHH', 0x801, 0, 0, 0x21, check, len(locked), len(content), len(called), 0)
        index += b'PK\1\2' + struct.pack('<HH', 20, 20) + same + struct.pack('<HHHII', 0, 0, 0, 0, len(body)) + called
        body += b'PK\3\4' + struct.pack('<H', 20) + same + called + locked
    return body + index + b'PK\5\6' + struct.pack('<HHHHIIH', 0, 0, len(files), len(files), len(index), len(body), 0)
