# Battle AI experiments

[Run the arena](ai-lab.md#arena-and-self-play). Defence wins require zero attacker stars. A paired score awards half a point for a tie. Each row uses its own matched starts.

| Experiment | Benchmark and result | Decision |
| --- | --- | --- |
| Mini Siege v2 PUCT24 | Against the original rules on 1,322 settled pairs, Mini won 268, tied 921 and lost 133. Its family-averaged score was 54.92%. | Keep both baselines. |
| Search depth | PUCT1024 scored 52.66% against PUCT512 over 4,800 raids. Training on deeper searches yielded 50.33% at equal inference cost. | Measure search and training gains separately. |
| Puzzle training | The tuned policy scored 48.38% against gen-001 over 200 standard raid pairs. Only 26 of 89 puzzle starts had a proven winner within the audit horizon. | Keep puzzles for tactical checks. |
| Alternating training | Against Mini on 80 pairs, G2 earned 133 stars versus 110 initially. Defence held 9 of 81 raids both before and after training. | Track each side separately. |
| Attack generations | On 77 common starts against Mini, the initial attack and G1–G4 earned 108, 124, 129, 134 and 136 stars. New training families fell from 48 to 14. | Refresh training layouts. |
| Attack timing | On 126 starts, the initial policy earned 188 stars and G5 earned 254. Switching to G5 after turn 12 earned 243. Reversing the order earned 186. | Include later decisions. |
| Extra defence options | Adding 12 choices to Mix raised wins from 13 to 18 in 135 G5 pairs and lowered them from 13 to 10 in 129 adapted-attack pairs. | Test multiple opponents. |
| Paired defence scoring | On 524 synthetic raids the candidate won 313 versus 312 for Mix +12. Both conceded 393 stars. | Keep the parent. |
| Learning defensive sequences | On 47 development pairs, the parent, rescue, wider search and retrained defence won 2, 3, 2 and 2, conceding 107, 111, 117 and 116 stars. | Keep the parent. |
| Two-sided star self-play | Five rounds gave 157 vs 156 defence wins in 460 pairs and 230 vs 227 attack wins in 348. Replacing one defence decision on 94 common settled starts gave 37 stock wins, 41 with 96 extra simulations and 42 with 512. | Keep G5 and G2. Use 96 for training. Strength gains remain unconfirmed. |
| Self-play audit | G5 beat G2 on 59.4% of old synthetic starts, 75.7% of 115 new settled starts and 92.0% of real replay starts. Diverse probes yielded 14 vs 13 winner changes across 348 pairs. | Keep G2 and G5. Verify teacher gains and action rankings before carrying updates. |
| Frozen defence evaluations | On 669 synthetic pairs, round 3 won 186 vs 195 for G2 and conceded 1,087 vs 1,061 stars. It won 6 vs 4 on 50 replay pairs. Swapping the first differing move reversed both outcomes in 12 of 57 complete winner-change cases. | Keep G2. Preserve planner memory in move tests and reuse screened candidates for training. |
| Cross-generation transfer | G8 won 158/216 attacks vs 155 for G5. Across nine defence rounds, 28 of 84 independently confirmed rescues came from low-priority moves. In 2,040 final pairs D1 won 586 vs 599 for G2 and conceded 3,300 vs 3,277 stars. | Keep G5 and G2. Expand the rescue validation set. |
| Continuous defence | After stricter replay checks and training on verified alternatives, the candidate won 221/794 vs 213 for G2 and conceded 1,289 vs 1,312 stars. The 95% win difference interval was −1.39 to +3.40 pp. | Retain the learner for research and keep G2 live. |
| Mutual adaptation | In 17 generations defence gained 44 wins and conceded 63 fewer stars in 3,560 pairs. Attack gained 4 wins in 3,544. The planner favoured every required move in only 2 of 81 winning lines. Longer value training tied at 60 wins each in 214 fresh pairs. | Keep G10 and D7. Verify that defenders can play the follow-up moves and investigate the increase in unfinished raids against G5. |
