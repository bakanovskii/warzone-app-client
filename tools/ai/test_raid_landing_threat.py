"""Collision and selection rules for deployment charge exposure."""

import unittest

if __package__:
    from . import raid_landing_threat as threat
else:
    import raid_landing_threat as threat


def lane(path, heavy=False):
    a = [0] * 17
    a[0], a[12], a[16] = len(path) - 1, 1, 1
    d = [0] * 17
    d[6:9] = [3 / 16, 1 / 8, 3 / 8]
    d[10], d[11], d[13], d[16] = int(heavy), 1, 1, 1
    return dict(shape=[1, len(path)], terrain=path, units=[a, d])


class ThreatTests(unittest.TestCase):
    def test_transit_and_stop_are_different(self):
        for path, heavy, expected in [
            ("11001", False, 3),
            ("11001", True, 0),
            ("12001", False, 0),
            ("10011", False, 0),
            ("100001", False, 0),
            ("11", False, 0),
            ("10001", True, 3),
        ]:
            with self.subTest(path=path, heavy=heavy):
                self.assertEqual(threat.extra_power(lane(path, heavy)), {0: expected})

    def test_diagonal_and_only_selected_shooter_can_charge(self):
        board = lane("1001")
        board.update(shape=[3, 4], terrain="1222" + "2002" + "1221")
        board["units"][0][1] = 2
        d = board["units"][1].copy()
        d[1], d[6] = 2, 5 / 16
        board["units"].append(d)
        self.assertEqual(threat.charge_sources(board), {0: [1, 2]})
        self.assertEqual(threat.extra_power(board), {0: 5})

    def test_ignore_unavailable_and_direct_shooters(self):
        for column, value in [(11, 0), (13, 0), (16, 0), (6, 0), (7, 4 / 8)]:
            board = lane("10001")
            board["units"][1][column] = value
            self.assertEqual(threat.charge_sources(board), {0: []})

    def test_bad_map(self):
        for board in [
            lane("1X1"),
            dict(lane("101"), shape=[1, 2]),
            dict(lane("101"), terrain="11", shape=[1, 2]),
        ]:
            with self.assertRaises(ValueError):
                threat.charge_sources(board)
