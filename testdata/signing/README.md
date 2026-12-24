# Signatures made by the `minisign` tool

Made on 2026-12-19 with minisign 0.12, not with this project's code, so that
the tests hold `kelir verify` to the tool itself (KARF R-32).

- `minisign.pub`: the public key. Its secret key was made for these files and
  then deleted.
- `checksum.txt`: the message, a package's `checksum` string with no line break.
- `prehashed.minisig`: `minisign -S -t "pluginId=procurement version=1.0.0"`.
- `legacy.minisig`: the same with `-l`. PMS 1.1.0 §2.1 refuses a legacy
  signature (2026-12-20), and this file is what the test refuses.
