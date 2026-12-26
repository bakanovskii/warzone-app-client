"""Small public fixtures for the multi-horizon raid model."""

import io
import unittest

import torch

if __package__:
    from . import raid_attack_exchange as exchange
    from .test_raid_attack_phase import board
else:
    import raid_attack_exchange as exchange
    from test_raid_attack_phase import board


class ExchangeTests(unittest.TestCase):
    def setUp(self):
        torch.manual_seed(430)
        self.model = exchange.ExchangeRanker()
        self.x = torch.randn(4, 2, exchange.INPUT_WIDTH)
        self.model.calibrate(self.x)
        self.target = torch.randn_like(self.model(self.x)["exchange"])
        self.mask = torch.ones(self.target.shape[:-1], dtype=torch.bool)

    def test_features_match_the_frozen_spatial_head(self):
        encoder = exchange.phase.ContinuationAttack().eval()
        b = board()
        choices = [dict(index=j, q=0.1, visits=5, forced=1) for j in (3, 0, 1)]
        rows = exchange.candidate_features(encoder, b, choices)
        self.assertEqual(rows.shape, (3, exchange.INPUT_WIDTH))
        self.assertFalse(rows.requires_grad)
        full = exchange.phase.batch([exchange.phase.encode(b, tactical=True, range_aware=True)])
        with torch.no_grad():
            pred = encoder(full)["preference"][0, [3, 0, 1]]
            own = encoder.preference(encoder.continuation(rows[:, : -exchange.MENU_WIDTH]))
        torch.testing.assert_close(pred, own[:, 0])
        for bad in (
            [choices[0]] * 2,
            [choices[0], dict(choices[1], index=-1)],
            [choices[1], dict(choices[0], visits=0)],
        ):
            with self.assertRaises(ValueError):
                exchange.candidate_features(encoder, b, bad)
        with self.assertRaises(ValueError):
            exchange.candidate_features(encoder, board(True), choices)

    def test_missing_horizons_do_not_supply_targets(self):
        self.mask[0, 0, 1:] = False
        self.mask[1] = False
        out = self.model(self.x)
        pred = out["exchange"]
        pred.retain_grad()
        self.target[~self.mask] = float("nan")
        loss = self.model.exchange_loss(out, self.target, self.mask)
        self.assertTrue(torch.isfinite(loss))
        loss.backward()
        self.assertEqual(pred.grad[~self.mask].abs().sum(), 0)
        self.assertGreater(pred.grad[self.mask].abs().sum(), 0)
        self.assertGreater(self.model.hidden[0].weight.grad.abs().sum(), 0)
        self.mask[:] = False
        self.assertEqual(self.model.exchange_loss(out, self.target, self.mask), 0)

    def test_partial_outcomes_and_equal_pairs(self):
        stars = torch.tensor([[3, -1], [-1, -1], [0, 2], [1, 1]])
        out = self.model(self.x)
        for key in ("preference", "stars"):
            out[key].retain_grad()
        self.model.outcome_loss(out, stars).backward()
        self.assertEqual(out["preference"].grad[:2].abs().sum(), 0)
        self.assertGreater(out["preference"].grad[2, 0], 0)
        self.assertLess(out["preference"].grad[2, 1], 0)
        self.assertGreater(out["stars"].grad[0, 0].abs().sum(), 0)
        self.assertEqual(out["stars"].grad[stars < 0].abs().sum(), 0)

    def test_correct_damage_forecast_has_no_margin_gradient(self):
        # A true prediction of one hit point should stay one hit point even
        # when the comparison classifier still gives both actions equal odds.
        actual = torch.zeros_like(self.target)
        actual[:, 1, :, 0] = 1
        actual[:, 0, :, 1] = 2
        for mode, width in (("swing", 1), ("per_side", 3)):
            model = exchange.ExchangeRanker(ranking=mode)
            pred = actual.clone().requires_grad_()
            rank = torch.zeros((*actual.shape[:-1], width), requires_grad=True)
            loss = model.exchange_loss({"exchange": pred, "comparison": rank}, actual, self.mask)
            loss.backward()
            self.assertEqual(pred.grad.abs().sum(), 0)
            self.assertTrue((rank.grad[:, 0] < 0).all())
            self.assertTrue((rank.grad[:, 1] > 0).all())
        baseline = exchange.ExchangeRanker(ranking="shared")
        pred = actual.clone().requires_grad_()
        baseline.exchange_loss({"exchange": pred}, actual, self.mask).backward()
        self.assertGreater(pred.grad.abs().sum(), 0)

    def test_order_and_checkpoint_round_trip(self):
        f = io.BytesIO()
        torch.save(self.model.state_dict(), f)
        f.seek(0)
        other = exchange.ExchangeRanker()
        other.load_state_dict(torch.load(f, weights_only=True))
        a = self.model(self.x)
        b = other(self.x.flip(1))
        for key in a:
            torch.testing.assert_close(a[key], b[key].flip(1))
        stars = torch.tensor([[2, 3], [-1, 0], [0, 1], [3, 3]])
        torch.testing.assert_close(
            self.model.outcome_loss(a, stars), other.outcome_loss(b, stars.flip(1))
        )
        torch.testing.assert_close(
            self.model.exchange_loss(a, self.target, self.mask),
            other.exchange_loss(b, self.target.flip(1), self.mask.flip(1)),
        )


if __name__ == "__main__":
    unittest.main()
