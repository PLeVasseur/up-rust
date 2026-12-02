#!/usr/bin/env python3
# Copyright (c) 2026 Contributors to the Eclipse Foundation
# SPDX-License-Identifier: Apache-2.0
"""Exercise constructor probe artifact selection and controls across Cargo layouts."""
import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import check_wire_constructor as probe


class ConstructorProbeTests(unittest.TestCase):
    def exercise(self, per_unit, negative_succeeds=False):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            target = root / 'target'
            if per_unit:
                sdk = target / 'debug/.fingerprint/up-rust-unit/libup_rust.rlib'
                dependency = target / 'debug/.fingerprint/dependency-unit/libdependency.rlib'
            else:
                sdk = target / 'debug/libup_rust.rlib'
                dependency = target / 'debug/deps/libdependency.rlib'
            for artifact in (sdk, dependency):
                artifact.parent.mkdir(parents=True, exist_ok=True)
                artifact.write_bytes(b'artifact')
            fixture_dir = root / 'tests/ui'
            fixture_dir.mkdir(parents=True)
            for name in ('native_required_wire_without_agreement.rs',
                         'stable_container_requires_agreement.rs',
                         'stable_container_with_agreement.rs'):
                (fixture_dir / name).write_text('const REQUIRES_NATIVE_AGREEMENT: bool = true;')
            messages = '\n'.join(json.dumps({
                'reason': 'compiler-artifact',
                'manifest_path': str(root / ('Cargo.toml' if artifact == sdk else 'dep/Cargo.toml')),
                'target': {'name': 'up_rust' if artifact == sdk else 'dependency'},
                'filenames': [str(artifact)],
            }) for artifact in (dependency, sdk))
            rustc_commands = []
            executions = []

            def run(argv, **kwargs):
                if argv[0] == 'cargo':
                    self.assertIn('--locked', argv)
                    return subprocess.CompletedProcess(argv, 0, messages, '')
                if argv[0] == 'rustc':
                    rustc_commands.append(argv)
                    self.assertEqual(argv[argv.index('--extern') + 1], 'up_rust=' + str(sdk))
                    self.assertIn('-Dwarnings', argv)
                    directories = {argv[i + 1] for i, value in enumerate(argv) if value == '-L'}
                    self.assertIn('dependency=' + str(dependency.parent), directories)
                    binary = Path(argv[argv.index('-o') + 1])
                    if binary.name in ('negative', 'stable-negative'):
                        return subprocess.CompletedProcess(argv, 0 if negative_succeeds else 1, '',
                            'error[E0080]: this wire requires an explicit native agreement constructor')
                    binary.write_bytes(b'positive-control')
                    return subprocess.CompletedProcess(argv, 0, '', '')
                executions.append(Path(argv[0]).name)
                return subprocess.CompletedProcess(argv, 0, '', '')

            with patch.object(probe, 'ROOT', root), \
                 patch.dict(os.environ, {'CARGO_TARGET_DIR': str(target)}), \
                 patch('sys.argv', ['check_wire_constructor.py', '--toolchain', 'test']), \
                 patch.object(probe.subprocess, 'run', side_effect=run), \
                 contextlib.redirect_stdout(io.StringIO()):
                if negative_succeeds:
                    with self.assertRaisesRegex(AssertionError, 'unexpectedly built'):
                        probe.main()
                    self.assertFalse(executions)
                    return
                self.assertEqual(probe.main(), 0)
            self.assertEqual(len(rustc_commands), 4)
            self.assertEqual(executions, ['control', 'stable-control'])
            receipt = json.loads((target / 'constructor-probe/test/RESULT.json').read_text())
            self.assertEqual(receipt['sdk_library'], str(sdk))

    def test_shared_dependency_directory(self):
        self.exercise(per_unit=False)

    def test_per_unit_dependency_directories(self):
        self.exercise(per_unit=True)

    def test_negative_control_must_still_fail(self):
        self.exercise(per_unit=False, negative_succeeds=True)


if __name__ == '__main__':
    unittest.main()
