#!/usr/bin/env python3
"""Self-test for tools/search_diff.py's compare_results oracle.

Ensures real outcome differences (including with --state '#...' annotations, unexpected port limit
errors, and wrong answers when C hits a limit) are always reported as differences.
"""
import os
import tempfile
import unittest
from unittest import mock

import bench
from parse_diff import build
import search_diff as sd


class CompareResultsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        build('search_dump')
        cls.c_exe = os.path.join(sd.OUT, 'search_dump')

    def test_detects_non_limit_difference(self):
        line = 'utf8 256 0 100000 0 0 0 61 61\n'
        c_out = ['R 0=0,1;/0/ 0=0,1;']
        rs_out = ['R -1/-1/ -1']
        crashes, diffs, verified, capped = sd.compare_results([line], c_out, rs_out, [], self.c_exe)
        self.assertEqual(crashes, [])
        self.assertEqual(len(diffs), 1)
        self.assertEqual((verified, capped), (0, 0))

    def test_state_catches_leaked_stack_and_outcome_diffs(self):
        line = 'utf8 256 0 100000 0 0 0 61 61\n'
        # Same outcomes, C grew stack (#320,2) while one_pass avoided it (#-): allowed under ADR-0006.
        c_grew = ['R -1#320,2/-1#320,2/ -1#320,2']
        rs_light = ['R -1#-/-1#-/ -1#-']
        _, diffs, _, _ = sd.compare_results([line], c_grew, rs_light, ['state'], self.c_exe)
        self.assertEqual(diffs, [])

        # C left no kept stack (#-) while port leaked one (#160,2): MUST fail.
        c_none = ['R -1#-/-1#-/ -1#-']
        rs_leaked = ['R -1#160,2/-1#160,2/ -1#160,2']
        _, diffs, _, _ = sd.compare_results([line], c_none, rs_leaked, ['state'], self.c_exe)
        self.assertEqual(len(diffs), 1)

        # Differing outcomes with '#state': MUST be flagged as a difference.
        c_diff = ['R 319=319,320;#320,2/319#320,2/ 319=319,320;#320,2']
        rs_diff = ['R -15#-/-15#-/ -15#-']
        _, diffs, _, _ = sd.compare_results([line], c_diff, rs_diff, ['state'], self.c_exe)
        self.assertEqual(len(diffs), 1)

    def test_full_state_requires_exact_kept_stack_parity(self):
        line = 'utf8 256 0 100000 0 0 0 61 61\n'
        c_out = ['R -1#320,2/-1#320,2/ -1#320,2']
        # Exact match passes.
        _, diffs, _, _ = sd.compare_results([line], c_out, list(c_out), ['state', 'full'], self.c_exe)
        self.assertEqual(diffs, [])
        # Differing kept cap (#320,2 vs #160,2) MUST fail in --full --state.
        rs_cap = ['R -1#160,2/-1#160,2/ -1#160,2']
        _, diffs, _, _ = sd.compare_results([line], c_out, rs_cap, ['state', 'full'], self.c_exe)
        self.assertEqual(len(diffs), 1)
        # Missing kept stack (#320,2 vs #-) MUST fail in --full --state.
        rs_none = ['R -1#-/-1#-/ -1#-']
        _, diffs, _, _ = sd.compare_results([line], c_out, rs_none, ['state', 'full'], self.c_exe)
        self.assertEqual(len(diffs), 1)

    def test_port_limit_error_where_c_succeeds_is_diff(self):
        line = 'utf8 256 0 100000 0 0 0 61 61\n'
        c_out = ['R -1/-1/ -1']
        for code in ('-15', '-17', '-18'):
            rs_out = [f'R {code}/{code}/ {code}']
            _, diffs, _, _ = sd.compare_results([line], c_out, rs_out, ['state'], self.c_exe)
            self.assertEqual(len(diffs), 1, f'port {code} vs C -1 should diff')

    def test_c_limit_oracle_checks_unlimited_c_answer(self):
        # Pattern 'a' on 'a' (3 start offsets: 0, 1, 2): unlimited C matches 0..1 at start 0, -1 at 1 and 2.
        line = 'utf8 256 0 1 0 0 0 61 61\n'
        c_out = ['R -17/-17/ -17 -1/-1/ -1 -1/-1/ -1']

        # Port matches unlimited C -> verified relaxed-limit win.
        rs_ok = ['R 0=0,1;/0/ 0=0,1; -1/-1/ -1 -1/-1/ -1']
        _, diffs, verified, capped = sd.compare_results([line], c_out, rs_ok, [], self.c_exe)
        self.assertEqual(diffs, [])
        self.assertEqual((verified, capped), (1, 0))

        # Port disagrees with unlimited C -> MUST be flagged as a difference.
        rs_bad = ['R -1/-1/ -1 -1/-1/ -1 -1/-1/ -1']
        _, diffs, verified, capped = sd.compare_results([line], c_out, rs_bad, [], self.c_exe)
        self.assertEqual(len(diffs), 1)
        self.assertEqual((verified, capped), (0, 0))

    def test_kept_stack_excuses_only_what_a_fresh_c_search_confirms(self):
        # Two starts: at the first both hit a limit, at the second only C succeeds.
        line = 'utf8 256 0 85 0 321 0 61 61\n'
        c_out = ['R -17/-17/ -17 0=0,1;/0/ 0=0,1;']
        rs_out = ['R -15/-15/ -15 -15/-15/ -15']
        for fresh, count in (
            ('R -17/-17/ -17 -15/-15/ -15', 0),
            ('R -15/-15/ -15 0=0,1;/0/ 0=0,1;', 1),
            ('R -17/-17/ -17 -17/-17/ -17', 1),
        ):
            with mock.patch.object(sd, 'run_parallel', return_value=[fresh]):
                _, diffs, _, _ = sd.compare_results([line], c_out, rs_out, ['shared'], self.c_exe)
            self.assertEqual(len(diffs), count, fresh)


class BenchVerifyTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        bench.build()
        cls.c_exe = os.path.join(bench.OUT, 'bench-c')

    def test_limit_relaxed_verified_and_catches_wrong_answer(self):
        # Pattern 'a' on 'aba': unlimited C scan returns matches at 0..1 (1+1=2) and 2..3 (1+3=4) -> 6.
        with tempfile.NamedTemporaryFile('wb', delete=False) as f:
            f.write(b'aba')
            path = f.name
        try:
            # Matching checksum when C hit -17 -> verified.
            ok, note = bench.verify_outcome([{(-17_000_000, -17)}, {(6, 0)}], 'a', bench.CG, path, 'w', self.c_exe)
            self.assertTrue(ok, note)
            self.assertIn('verified', note)

            # Wrong checksum when C hit -17 -> MUST fail.
            ok, note = bench.verify_outcome([{(-17_000_000, -17)}, {(999, 0)}], 'a', bench.CG, path, 'w', self.c_exe)
            self.assertFalse(ok, note)
            self.assertIn('DIFFERENT vs unlimited C', note)

            # Port hitting a limit where C succeeded -> MUST fail.
            ok, note = bench.verify_outcome([{(6, 0)}, {(-17_000_000, -17)}], 'a', bench.CG, path, 'w', self.c_exe)
            self.assertFalse(ok, note)
        finally:
            os.unlink(path)


if __name__ == '__main__':
    unittest.main()
