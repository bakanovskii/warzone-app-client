# Browser events

[Winter map](winter_map.yml) controls the default snow setting on the home and PvP maps in the browser. Use an ISO 8601 timestamp with seconds and an explicit UTC offset. The cutoff is exclusive. At that instant the browser starts using its separate off-season preference, which defaults to off. Manual changes remain local to the browser. An active game uses its server clock offset.

The web build embeds only the validated cutoff in milliseconds in the versioned app.js. The server event digest excludes this directory. Keep rewards, eligibility and credentials out of public settings. The browser never downloads event files.

Run `python3 -B -m unittest discover -s tools/build -p test_web_events.py` and `npm --prefix web test` before rebuilding the web shell. A date change takes effect after the new shell loads. A loaded game can cross the cutoff without a reload.
