"""Small CPU checks for complete, causal defence menus."""

import unittest

import torch

if __package__:
    from .raid_reply_model import ReplyModel, negative_log_likelihood, winners
else:
    from raid_reply_model import ReplyModel, negative_log_likelihood, winners


def sample():
    # Three observations from one game, then two from another.
    units = torch.zeros(5, 4, 21)
    units[:, 1:, :2] = torch.tensor([[3, 5], [2, 2], [6, 3]])
    units[:, 1:, 16] = 1
    units[:, 1:3, 13] = 1
    units[:, 3, 12] = 1
    units[:, 1:, 4:8] = 0.5
    menu = [[0, 0, 0, -1, -1], [2, 1, 0, 3, 4], [3, 2, 3, 6, 3]]
    return dict(
        units=units,
        cmd=torch.tensor(menu * 5),
        tact=torch.randn(15, 32),
        g=torch.randn(5, 9),
        terrain=torch.randint(0, 3, (5, 9, 8)),
        turn=torch.arange(5).repeat_interleave(3),
        choice=torch.tensor([1, 5, 8, 11, 12]),
        seq=torch.tensor([[0, 1, 2], [3, 4, -1]]),
        game=torch.tensor([0, 0, 0, 1, 1]),
        step=torch.tensor([0, 1, 2, 0, 1]),
    )


class ReplyTests(unittest.TestCase):
    def setUp(self):
        torch.manual_seed(45)
        torch.set_num_threads(1)

    def test_loss_and_gradient_match_separate_menus(self):
        x = torch.tensor([-50.0, 800.0, 799.0, 0.0, -900.0, 0.0, 2.0], requires_grad=True)
        turn = torch.tensor([0, 1, 1, 2, 2, 2, 2])
        pick = torch.tensor([0, 2, 5])
        losses = negative_log_likelihood(x, turn, pick)
        target = torch.stack(
            [-v.log_softmax(0)[i] for v, i in zip(x.split([1, 2, 4]), [0, 1, 2], strict=True)]
        )
        torch.testing.assert_close(losses, target)
        for actual, expected in zip(
            torch.autograd.grad(losses.sum(), x), torch.autograd.grad(target.sum(), x), strict=True
        ):
            torch.testing.assert_close(actual, expected)

    def test_native_tie_breaks_and_top_three(self):
        x = torch.tensor([0.0, 0.0, 0.0, 0.0, -1.0, -2.0, -1.0, -3.0, -4.0])
        best, top = winners(x, torch.tensor([0] * 4 + [1] * 4 + [2]), torch.tensor([3, 5, 8]))
        self.assertEqual(best.tolist(), [0, 4, 8])
        self.assertEqual(top.tolist(), [False, True, True])

    def test_reply_may_affect_only_later_turns_of_the_same_game(self):
        x = sample()
        for spatial in (False, True):
            for history in (False, True):
                model = ReplyModel(history=history, spatial=spatial)
                y = model(x)
                for t in range(5):
                    labels = x["choice"].clone()
                    labels[t] = 3 * t + (labels[t] + 1) % 3
                    shifted = model(dict(x, choice=labels))
                    game = x["game"][x["turn"]]
                    later = (x["turn"] > t) & (game == x["game"][t])
                    torch.testing.assert_close(y[~later], shifted[~later])
                    self.assertEqual(bool((y != shifted).any()), history and bool(later.any()))

    def test_no_future_board_or_other_game_in_first_prediction(self):
        x = sample()
        model = ReplyModel(history=True, spatial=True)
        expected = model(x)
        x["terrain"][1:3] = 0
        x["units"][1:3] = 0
        x["tact"][3:9] *= 20
        actual = model(x)
        torch.testing.assert_close(expected[:3], actual[:3])
        torch.testing.assert_close(expected[9:], actual[9:])

    def test_backpropagation_in_spatial_and_temporal_blocks(self):
        x = sample()
        model = ReplyModel(history=True, spatial=True)
        loss = negative_log_likelihood(model(x), x["turn"], x["choice"]).sum()
        loss.backward()
        for p in (model.memory.weight_ih_l0, model.map[0].weight, model.action[0].weight):
            self.assertTrue(torch.isfinite(p.grad).all() and p.grad.abs().sum() > 0)


if __name__ == "__main__":
    unittest.main()
