#!/usr/bin/env python3
"""The disks of a deleted pool get clean, though Linux keeps putting the array together again."""
import unittest
from unittest import mock

import storage_pool_agent as agent


class Linux:
    """Two disks of an array that is made anew after it was stopped, `again` times."""

    def __init__(self, again, stuck=()):
        self.again, self.stuck, self.marked, self.arrays = again, stuck, {'/dev/sdx', '/dev/sdy'}, {}

    def run(self, argv, timeout=0):
        if argv[0] == 'udevadm':
            if self.again and self.marked and not self.arrays:
                self.again -= 1
                self.arrays = {disk: '/dev/md127' for disk in self.marked}
        elif argv[:2] == ['mdadm', '--stop']:
            self.arrays = {disk: array for disk, array in self.arrays.items() if array != argv[2]}
        elif argv[0] == 'wipefs':
            if argv[-1] in self.arrays or argv[-1] in self.stuck:
                return 1, 'probing initialization failed: Device or resource busy'
            self.marked.discard(argv[-1])
        else:
            raise AssertionError(argv)
        return 0, ''


class Wipe(unittest.TestCase):
    def wipe(self, linux):
        with mock.patch.object(agent, 'run', linux.run), mock.patch.object(agent, 'md_members', lambda: dict(linux.arrays)), mock.patch.object(agent.time, 'sleep'):
            return agent.wipe_members(['/dev/sdx', '/dev/sdy'])

    def test_an_array_that_comes_back(self):
        for again in (0, 1, 3):
            linux = Linux(again)
            self.assertEqual((self.wipe(linux), linux.marked, linux.arrays), ([], set(), {}))

    def test_a_disk_that_stays_in_use_is_named(self):
        linux = Linux(1, stuck=('/dev/sdy',))
        self.assertEqual((self.wipe(linux), linux.marked), (['/dev/sdy'], {'/dev/sdy'}))


if __name__ == '__main__':
    unittest.main()
