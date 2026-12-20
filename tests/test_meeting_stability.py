import unittest

from meeting_stability import resource_blocks


def sample(t):
    return dict(elapsed_ms=t * 1000, cpu_percent_1core=138, footprint_kib_sum=t * 1024)


class StabilityTest(unittest.TestCase):
    def test_boundary_and_drain(self):
        blocks = resource_blocks(map(sample, range(5, 316, 5)), 310, 5)
        self.assertEqual([b["samples"] for b in blocks], [60, 2])
        self.assertEqual(blocks[0]["footprint_mib_peak"], 300)
        self.assertEqual(blocks[1]["footprint_mib_median"], 307.5)
        self.assertEqual(blocks[1]["cpu_1core_mean"], 138)

    def test_missing_reordered_or_truncated_trace_is_not_evidence(self):
        for times in ([], [5], [5, 10, 10, 20, 30], [5, 25, 30], [20, 25, 30]):
            with self.assertRaises(ValueError):
                resource_blocks(map(sample, times), 30, 5)
