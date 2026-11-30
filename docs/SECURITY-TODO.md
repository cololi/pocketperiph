# Known security issues (deferred)

Found in the security review of task 014 (desktop Wi-Fi, pairing, control channel) on 2026-11-30.
On the owner's instruction, fixing them is **deferred**: 014 was merged as reviewed, and these are fixed in a later task (planned as 017, before the final release).

`docs/PROTOCOL.md` already describes the hardened behaviour (the "Wi-Fi transport" sections Discovery, Reconnect, "Pairing while a session is active" and "Limits").
**The desktop code does not implement it yet.** Until 017 lands, the protocol document runs ahead of the code on the points below.

Scope: these issues apply to the Wi-Fi transport (TCP 47810) and the local control channel. Audio is still encrypted and authenticated (Noise). None of them leaks audio or keys. Their impact is denial of service, local abuse and log spoofing.

| # | Severity | Issue | Where | Planned fix |
| --- | --- | --- | --- | --- |
| S1 | Major | **Replayed IK message 1 takes the phone slot.** Anyone on the LAN who captured a reconnect handshake can replay message 1. The desktop treats the session as active before any HELLO, so the real phone gets Busy on both Wi-Fi and USB for about 5 s per replay. | `desktop` Wi-Fi handshake worker and server loop | The handshake worker decrypts the first transport record and requires a valid HELLO within 2 s before handing the session over (the decrypted frame is carried along as pending plaintext). Unconfirmed sessions never take the slot or cause Busy. Test with repeated replays while the real phone reconnects over Wi-Fi and USB. |
| S2 | Major | **USB pre-empts Wi-Fi by phone name.** Any local process that can reach 127.0.0.1:47800 can kick an authenticated Wi-Fi session by sending a HELLO with the phone's name. | desktop session arbitration | Remove name-based pre-emption. While Wi-Fi is active, a USB HELLO gets Busy. The phone ends Wi-Fi itself (BYE) before switching to USB; the Android side (015) already does this. |
| S3 | Medium | **Pairing while a session is active burns the code without committing the key**, and a full server-loop queue also burns it. | desktop pairing path | Complete the pairing (commit, HELLO_ACK Ok), then BYE reason 0 and close. Never burn the code without committing. Test both cases. |
| S4 | Medium | **No limits on unfinished handshakes.** A flood of half-open connections from one IP can exhaust the handshake workers. | desktop Wi-Fi listener | At most 2 unfinished handshakes per source IP and 16 in total, dropping the oldest when full. 1 s deadline for the preface, 5 s for the whole handshake. Test with a flood from one IP while the real phone reconnects. |
| S5 | Medium | **`unpair` does not revoke live sessions.** A phone's live or queued sessions keep running after it is unpaired. | desktop `unpair` command and server loop | `unpair` sends BYE and closes every live and queued session of that phone. Test. |
| S6 | Medium | **The control channel is a TCP port with a bearer token.** Any local user can reach it, and the client cannot tell that it is talking to the real daemon. | desktop control channel (`pair` / `unpair` / status) | Unix: a Unix domain socket inside a 0700 directory in the config dir. Windows: a named pipe with an owner-only DACL and FILE_FLAG_FIRST_PIPE_INSTANCE. Delete it on shutdown. Both sides prove the token with HMAC over nonces. No TCP control port. |
| S7 | Low | **Control characters in phone names are not stripped** before logging, printing or storing, which allows terminal escape injection. | desktop name handling | Strip control characters on input. Test. |

The full worker brief for these fixes is in `wt/logs/fix-014.md` (outside the repo) and is reproduced by this table.
