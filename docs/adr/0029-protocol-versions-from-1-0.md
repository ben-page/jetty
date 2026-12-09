# 0029. Protocol versions from 1.0: a frozen handshake, negotiation and variant-only changes

- Status: Accepted
- Date: 2026-12-09
- Deciders: owner, Claude session

## Context
Spec §5.3: a newer client that finds an older server says so and offers to restart the server now or later, and "the
protocol is versioned so that a newer client can still list and attach to an older server for at least one release".
Until now, ADR-0012's wire evolution was all-or-nothing: every wire change bumped `PROTO_VERSION`, and a client and
server of different versions refused each other at the handshake (`Incompatible`). That was right while every build
was a development build. From 1.0, a user who upgrades Jetty keeps the old server running until they choose to end its
terminals, so a new client must work with the previous release's server.

Two facts constrain the design:

- **The framing refuses trailing bytes.** `FrameReader::read_msg` decodes a frame with postcard's `take_from_bytes`
  and treats any bytes left over as an error ("trailing bytes after message", `InvalidData`). Checked before this ADR:
  a `Hello` frame with 4 extra bytes is refused that way. A frame that is too short fails as an unexpected end.
- **Postcard encodes by position.** An enum variant is its index and a struct's fields follow in order, with no
  lengths or names. `ClientMsg::Hello` is variant 0, `ServerMsg::Welcome` is variant 0 and `ServerMsg::Incompatible`
  is variant 1.

So a peer of an older build cannot read a message whose shape grew, and it fails the whole frame on a variant it does
not know.

## Decision
This amends ADR-0012's "Wire evolution" from 1.0 on. ADR-0012 still holds for what it does not cover here: bump
`PROTO_VERSION` on every wire change, and pin bytes in `jetty-protocol/tests/golden.rs`.

- **The handshake is frozen.** `Hello { proto, client_version }`, `Welcome { proto, server_version }` and
  `Incompatible { server_proto, server_version }` keep their variant indices and fields forever.
  `golden.rs`'s `handshake_messages_are_frozen` compares their framed bytes with literal arrays written by hand,
  which are never regenerated.
- **Negotiation.** The client announces its newest version in `Hello.proto`. The server answers
  `Welcome { proto: pick_proto(SUPPORTED_PROTOS, hello.proto) }`: the newest version it speaks that is not above the
  client's. With no such version it answers `Incompatible`. The client accepts a `Welcome` whose version is in its own
  `SUPPORTED_PROTOS` (`accepts`), and treats any other as incompatible. Both functions are pure, in
  `jetty-protocol/src/version.rs`.
  - Each side speaks a contiguous run of releases, so "the newest server version not above the client's newest" is
    the newest version both speak whenever one exists.
  - `Hello` carries no list of versions. A new field, or a new `Hello` variant, would be refused by every installed
    server's framing before it could answer `Incompatible`, and the client would see the server drop it instead of
    offering a restart.
- **Message order.** A client that speaks more than one version sends nothing after `Hello` until `Welcome` arrives,
  because the negotiated version decides how its later messages are encoded. A client that speaks one version may
  queue `Attach` right behind `Hello`, as v1.0 does. The server reads `Attach` only after it has sent `Welcome`, so it
  accepts both orders; `security.rs`'s `attach_after_welcome_is_accepted` pins the waiting order.
- **Changes are new variants only.** From 1.0, no field is appended to any message or nested type that a peer of a
  supported release decodes. A changed message is a new variant carrying a new struct. The old variant stays while a
  supported release still uses it.
- **The sender gates by the negotiated version.** A new variant, including a new value of a nested enum, goes only to
  a peer whose negotiated version has it. An older peer fails the whole frame on an unknown variant: the client
  treats it as the server gone, and the server drops the connection.
- **Who speaks what.** From v1.1, each client also speaks the previous release's version. A server speaks one
  version. An older client that meets a newer server is told to close the window and start Jetty again, as before.
- **Restart now or later.**
  - A client refused by an older server shows "Restart Now…" (the confirmation and stop of ADR-0015) and "Later".
    Later closes this window without detaching; the old server and its other windows keep running, and the next
    launch asks again.
  - A client connected to an older server on an older negotiated version (from v1.1) works, and shows a banner
    offering "Restart Now…" or "Later", which hides the banner for that window.
  - The banner is a pure function of the link state, the negotiated version and whether Later was chosen
    (`app/banner.rs`). The second case is built and tested now, and unreachable until a client speaks two versions.

## Alternatives considered
- **A list of versions in `Hello`,** with a server that decodes the old `Hello` shape first. Every server installed
  today refuses the longer frame, so a new client meeting one would see the connection drop with no "Restart Now…".
- **Allow appended fields, with per-version decode structs.** Each change to a message would then cost a type per
  supported version and a mapping between them; a new variant costs one type and keeps the old one untouched.
- **"Later" only hides the banner on a refused window:** it leaves a window that can show nothing.

## Consequences
- A release records its `PROTO_VERSION` in `crates/jetty-protocol/src/lib.rs`'s version list
  ([releasing](../rules/process/releasing.md)), so the next release knows which version its clients keep.
- A v1.1 change to a message is a new variant and a gate, never a field. v1.1 also adds the client's write gate
  (nothing after `Hello` until `Welcome`) and gating for every variant it adds.
- If servers ever speak a set of versions with a gap, negotiation needs a list. That comes as a new frozen message
  tried after `Incompatible`, which costs one more version bump.
- `SUPPORTED_PROTOS` is `[PROTO_VERSION]` in v1.0, so the "connected on an older version" path has no production
  caller yet.
