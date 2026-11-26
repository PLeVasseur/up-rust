#!/usr/bin/env python3
# Copyright (c) 2026 Contributors to the Eclipse Foundation
# Licensed under the Apache License, Version 2.0. SPDX-License-Identifier: Apache-2.0
"""Each core-gates run keeps its own command records, even when a process number repeats."""
import json
import pathlib
import sys
import tempfile
import unittest
from unittest import mock

import check_core_gates


class Observations(unittest.TestCase):
    def setUp(self):
        saved = (check_core_gates.COMMAND_LOG, check_core_gates.COMMAND_INDEX)
        self.addCleanup(lambda: (setattr(check_core_gates, 'COMMAND_LOG', saved[0]),
                                 setattr(check_core_gates, 'COMMAND_INDEX', saved[1])))
        directory = tempfile.TemporaryDirectory(prefix='core-gates-', dir=pathlib.Path(__file__).parent)
        self.addCleanup(directory.cleanup)
        self.target = pathlib.Path(directory.name)

    def run_gates(self):
        """One run as a fresh process: empty globals, process number 6 (as in the gate image)."""
        check_core_gates.COMMAND_LOG, check_core_gates.COMMAND_INDEX = None, 0
        with mock.patch.object(check_core_gates.os, 'getpid', return_value=6), \
                mock.patch.object(check_core_gates.Gates, '_print', return_value='test-host'):
            check_core_gates.Gates('stable', self.target)
        check_core_gates.run([sys.executable, '-c', 'print("observed")'])
        return check_core_gates.COMMAND_LOG

    def test_a_second_run_into_the_same_directory_starts_with_records_of_its_own(self):
        first = self.run_gates()
        records = {path.name: path.read_bytes() for path in first.iterdir()}
        second = self.run_gates()
        self.assertNotEqual(first, second)
        self.assertEqual({first.parent, second.parent}, {self.target / 'observations'})
        self.assertIn('-6-', second.name)
        self.assertEqual({path.name: path.read_bytes() for path in first.iterdir()}, records)
        self.assertEqual(sorted(path.name for path in second.iterdir()), ['1.json', '1.stderr', '1.stdout'])
        self.assertEqual(json.loads((second / '1.json').read_text())['exit'], 0)
        self.assertEqual((second / '1.stdout').read_text(), 'observed\n')


if __name__ == '__main__':
    unittest.main()
