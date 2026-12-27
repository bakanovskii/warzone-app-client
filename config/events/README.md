# Scheduled events

The server compiles the private definitions in this directory at build time. The [public schedule](public/README.md) is validated by the web builder and controls map presentation. It cannot grant rewards or change gameplay rules. The event manifest has an independent revision and digest. Changing a gift leaves the gameplay rules and client compatibility hash intact.

## Telegram gift

The first handler accepts the [New Year 2027](new_year_2027.yml) campaign. The file name identifies the permanent claims ledger. Keep that identity when adjusting a campaign. A new source of currency needs an explicit handler, a persistent per-account claim key and a client notification. The compiler rejects unregistered files and unsupported event kinds.

- Use the [same YAML style](../balance/README.md) as the game rules.
- Set `enabled` to allow new reservations. A disabled event cannot accept additional claims.
- Use a unique `start_param` with letters, digits, underscores or hyphens. The Mini App accepts only signed launch data.
- Set `allow_web_link` to let a signed-in player use `/?gift=newyear2027` on the website. Use the same marker as `start_param`. The website completes sign-in in the current tab and submits an authenticated POST before opening the profile. A link preview GET cannot reserve a gift. Both channels share one claim per account. Turning off web access leaves the signed Telegram link and pending claims intact.
- Use second-precision timestamps with an explicit UTC offset. The server includes `starts_at` and excludes `ends_at`. A null start preserves an open lower bound. Use Moscow midnight on the following day to include a full local date.
- `requirements.min_level` applies at reservation time. Players below the minimum need to reopen the link.
- The profile transaction credits `reward.banknotes` on return to base. The reservation stores the amount and event digest. A later change, deadline or deactivation leaves the reserved amount payable. A full wallet defers payment. Acknowledging a notice leaves the permanent claim intact.
- Older reservations and payments keep the original 100 banknotes. Their event digest is null. Keep this table during deployment and rollback. Before reverting to a server that always pays 100, check for pending reservations with other amounts.

## Review and release

Run these commands from the repository root.

```sh
python3 -B tools/balance/events.py
python3 -B tools/balance/test_events.py
```

Check the changes against existing links and pending claims. Record the new revision and reported digest in [manifest.yml](manifest.yml), then run `python3 -B tools/balance/events.py --check-release`. Build and restart the API from the same checkout. No event file is loaded by a running process.
