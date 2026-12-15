# Testing

```sh
cargo test --workspace            # unit, property and integration tests
cargo bench --workspace           # micro-benchmarks (criterion)
cd apps/desktop && npm run lint && npm run build
```

CI runs all of these on Windows and Ubuntu for every push.

## Coverage by requirement (as of 0.1.0)

| Requirement | Test(s) | Kind |
|---|---|---|
| Malformed network messages | `hostile_stream_bytes_never_panic`, `hostile_datagram_bytes_never_panic`, `trailing_bytes_rejected`, `unknown_variant_is_malformed` | property + unit |
| Oversized messages | `oversized_declared_length_rejected_before_payload_arrives`, `oversized_encode_is_refused_and_buffer_untouched` | unit |
| Protocol compatibility | `golden_*` byte tests, version negotiation tests | unit |
| Single input owner | `ownership_invariants` (arbitrary event sequences) | property |
| No input lost during handoff | `input_stays_local_until_grant_accepted`, `late_acceptance_is_revoked_not_honoured` | unit |
| Emergency restore | `emergency_from_every_state_routes_local` | unit |
| Connection loss recovery | `peer_loss_restores_local_immediately_then_releases_on_reconnect`, `connection_loss_releases_held_keys_and_buttons` | unit |
| Mouse button / modifier release | `drain_releases_in_safe_order_and_clears`, `drain_releases_everything_held` | unit + property |
| Watchdog | `watchdog_releases_after_silence` | unit |
| Duplicate / stale events | `duplicate_and_stale_input_dropped`, `motion_keeps_only_newest`, `click_fences_older_motion` | unit |
| Unauthorized controller | `grant_arbitration`, `wrong_peer_and_epoch_dropped` | unit |
| Config validation | `mf-config` tests | unit |
| Device authentication, unauthorized/revoked rejection | `unpaired_peer_is_refused_on_both_sides`, `one_sided_trust_is_refused`, `revoked_peer_is_refused`, `pairing_mode_and_session_mode_do_not_mix` | integration (loopback QUIC) |
| Pairing | `pairing_both_confirm_then_session_works`, `pairing_rejected_by_either_side_pairs_nobody`, `different_connections_give_different_codes` | integration |
| Input stream order, datagrams | `paired_peers_handshake_and_exchange_input`, `malformed_datagrams_are_counted_and_skipped` | integration |
| Key storage | `key_file_is_owner_only_and_loose_mode_refused`, `dpapi::roundtrip` (Windows) | unit |
| Edge handoff, motion, keys, clicks, wheel, return | `edge_handoff_motion_keys_and_return` (two full agents over loopback QUIC, scripted capture, recording injector) | end-to-end |
| Controller lost mid-session | `controller_loss_releases_held_keys_on_receiver` | end-to-end |
| Unpaired device cannot inject | `unpaired_device_cannot_connect_or_inject` | end-to-end |
| Key mapping HID ↔ evdev ↔ Windows scan codes | `keymap::tests` | unit |
| Screen edge mapping | `layout::tests` | unit |
| uinput coordinate mapping and wheel | `normalization_covers_full_range`, `smooth_wheel_accumulates_into_detents` | unit |
| Environment detection | `classifies_proc_input_devices`, `display_server_precedence`, `probe_runs_and_serializes` | unit |

## Not yet testable (and why)

| Requirement | Blocked on |
|---|---|
| Mouse/keyboard capture and injection | OS backends (M3). Needs a real desktop session: CI runners are headless, and Windows hooks need an interactive desktop. |
| Network interruption and reconnection | reconnect logic in the agent (rest of M2) and a real Wi-Fi link |
| Screen-edge transitions and coordinate mapping | screen manager (M4) |
| Clipboard, file transfer, drag and drop | M5–M7 |

## Hardware validation (manual)

### Linux injection (done 2026-12-15, Parrot, KDE Plasma 6.3 Wayland)

```sh
cargo run -p mf-platform --example uinput_check -- 100,100 914,514 1700,950
```

The cursor position was read back from KWin (`workspace.cursorPos`
through a KWin script) for each target. All targets landed on the exact
pixel, except at the top screen corners, where KWin pushes the cursor back
by one pixel (its screen-edge behaviour). The full receiver path was
checked the same way with two agents: `mukiraflow-agent remote-test
127.0.0.1:<port>` traced a square and the cursor ended on the requested
point. The grant was accepted in 1.6 ms.

These need the real Windows 11 laptop and the Parrot machine, and are
recorded in `tests/hardware/` as each milestone reaches them. Wayland
compositor behaviour and UIPI boundaries cannot be checked in a VM or on CI.
