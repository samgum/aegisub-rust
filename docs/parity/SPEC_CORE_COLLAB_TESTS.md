# Aegisub-Rust Parity Blueprint — Part 4: `libaegisub` Core, Wire-Compatible Collab Protocol & Unit Test Inventory

> Derived directly from upstream `samgum/Aegisub` (SGMY Fork v3.5.1).

## 1. `libaegisub` Core Primitives
- `Time` (`[0, 35_999_994]` ms, centisecond half-up rounding, ASS `H:MM:SS.cc`/`.mmm`, SRT `HH:MM:SS,mmm`), `SmpteFormatter`.
- `Color` (`#RGB`, `#RRGGBB`, `rgb()`, `rgba()`, SSA decimal, ASS `&HAABBGGRR` / `&HBBGGRR&`).
- `inline_string_encode/decode` (`<=0x1F`, `#`, `,`, `:`, `|` -> `#XX`), ASS `UUEncode/UUDecode` (+33 offset, 80-col wrap).
- `DialogueParser`: 5-state lexer (`INITIAL`, `OVR`, `ARG`, `TAGSTART`, `TAGNAME`) + `MarkDrawings` + `SplitWords` + `SyntaxHighlight` (15 styles + `SPELLING=32`).
- `Karaoke`: `KaraokeSyllable`, `SetLine`, `AutoSplit`, `AddSplit`, `RemoveSplit`, `SetStartTime`, `SetLineTimes`.
- `CalltipProvider`: tag prototype tables lengths 1..5, overload resolution.
- `CharacterCount`: grapheme clusters, `IGNORE_WHITESPACE/PUNCTUATION/BLOCKS`, `MaxLineLength`, `IndexOfCharacter`.
- `Charset`: BOM/magic detection, 100MiB/control-byte binary heuristic, UTF-8 validation, encoding conversion, built-in `ISO-6937-2` table.
- `VFR`: `Framerate` (CFR & VFR v1/v2 timecodes, `EXACT`/`START`/`END`, SMPTE drop-frame).
- `YCbCr`: H.273 matrices, `TV`/`PC` ranges, `to_effective`/`to_existing`/`to_best_practice`, `guess_colorspace`, `ycbcr_converter`.
- `KanaTable` & `KaraokeMatcher`: hiragana/katakana/romaji matching with 3-char lookahead & `は/wa`, `へ/e`, `っ/gemination`.
- `Keyframe`: 7 formats (Aegisub v1, XviD, FFmpeg/avconv, DivX, x264, WWXD).
- `LineWrap`: 5 modes (`Balanced_FirstLonger`, `Greedy`, `None`, `Balanced_LastLonger`, `Balanced`).
- `Hotkey`, `MRU` (7 keys), `Option`/`OptionValue` (nested `/` JSON + typed arrays), `Path` (9 `?tokens` + `?local->?cache`), `Thesaurus` (MyThes `.idx`/`.dat`), `ifind`, `tagless_find_helper`, `LogSink`, `Signal`.

## 2. Wire-Compatible Real-Time Collaboration (`aegisub-collab`)
- **Crypto**: SHA-256, HMAC-SHA256, HKDF-SHA256 (empty salt = 32 zero bytes), AES-256-GCM (12B nonce + CT + 16B tag), `SealPayload`/`OpenPayload` (28B overhead), Base64Url no-padding, Zero-Knowledge Invite Wrap (`InviteCodeIndexHash = sha256("idx:" + code)`, HKDF salt `"sgmy-invite-wrap:" + NormalizeRoomCode(room)`, info `"aegisub-sync-v1"`).
- **Permissions**: 11 bits (`0x001`..`0x400`, `PERM_ALL=0x7FF`), 7 roles (`Host=0x7FF`, `CoHost=0x3FF`, `Editor=0x1BF`, `Timer=0x19E`, `Translator=0x105`, `Typesetter=0x1EF`, `Viewer=0x000`), `RoomPolicy`, `CheckOpAllowed`, `CanModifyLockedLine`.
- **Binary Framing**: 16B BE header (`magic=0xA5`, `flags: 0x01 Bcast, 0x02 ExclSelf, 0x04 E2EE, 0x08 Zlib`, `from_peer_id`, `to_peer_id`, `seq`, `reserved=0`). Zlib if `>512B` (32MiB decompress cap), E2EE AES-256-GCM + 8192-entry anti-replay nonce FIFO.
- **Sync Engine**: `SyncUid = ((peer_id & 0xFFFFFF) << 40) | (++seq & 0xFFFFFFFFFF)`, deterministic `ComputeDocumentHash`, 7 `SyncOp` types (`ins/del/pat/ord/sty/inf/ext`), 3-Way Merge (500-rev history), `CollabUndoStack` (depth 100), `HostFailoverMachine` (epoch fencing + role priority ranking).
- **Transports**: WSS Relay + LAN Host TCP 36921 (max 64 peers) + UDP 36922 LAN Discovery (`AEGISUB_SYNC_LAN_V1`) + Relay HTTP Invite API.

## 3. Complete Upstream Unit Test Parity Targets (40+ Test Suites)
All unit tests from `tests/tests/*.cpp` are ported as Rust `#[test]` suites inside their respective crates (`time`, `smpte`, `color`, `uuencode`, `inline_string_encoding`, `dialogue_lexer`, `syntax_highlight`, `calltip_provider`, `character_count`, `charset`, `vfr`, `ycbcr`, `karaoke_matcher`, `keyframe`, `line_wrap`, `hotkey`, `mru`, `option`, `path`, `thesaurus`, `ifind`, `unicode`, `signals`, `audio`, `hdr_tonemap`, `collab_core`, `collab_sync_behavior`, `lyric_readers`, `update_checker`, `language_match`, `word_split`, `block_cache`).
