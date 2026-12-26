> **Türkçe:** [PERFORMANCE.tr.md](PERFORMANCE.tr.md)

# Performance Measurements

> **Status: In progress.** The targets of [VISION.md](VISION.md) are written for a Raspberry Pi 4. These numbers come from a much stronger computer, so they show what the program does, not that the targets are met on a Raspberry Pi 4. That measurement is still to be made ([ROADMAP.md](ROADMAP.md) §8).

## 1. How to measure

```bash
cargo install --locked --path crates/apeiron-cli
scripts/measure.py ~/.cargo/bin/apeiron /an/empty/folder
```

The script makes its own test data, runs each scenario with the installed program and prints a table. It uses its own home folder inside the given folder, needs about three times `--big-gb` (default 10) of free disk and does not remove the folder. `--files` changes the number of small files (default 100000).

## 2. Results

Measured on 2026-12-27 on Linux with 20 logical processors, 16 GB of memory and an NVMe disk, with random data, which cannot be compressed or deduplicated.

| Scenario | Target on a Raspberry Pi 4 | Before (after 0.14.0) | Now | Peak memory now |
| --- | --- | --- | --- | --- |
| First backup of 100000 files of 16 KiB | — | 14.7 s | 2.4 s | 104 MiB |
| Backup of the same files, unchanged | Under 10 s | 0.5 s | 0.6 s | 32 MiB |
| Reading the history of that backup | Under 2 s | 0.1 s | 0.0 s | 32 MiB |
| Finding a file by name among them | Under 2 s | 0.1 s | 0.1 s | 32 MiB |
| Restoring those files | — | 85.5 s | 2.7 s | 32 MiB |
| Checking the repository that holds them | — | 9.5 s | 0.6 s | 56 MiB |
| Adding one file of 10 GiB | Under 256 MiB of memory | 20.6 s | 12.5 s | 168 MiB |
| Backup of that file, unchanged | — | 0.1 s | 0.1 s | 33 MiB |
| Restoring that file | — | 18.4 s | 13.0 s | 81 MiB |
| The background service, idle | Under 50 MiB of memory | — | — | 12 MiB |
| Sending the rest after a push of 10 GiB stopped half way | At most one pack, about 32 MiB, twice | 18.3 s | 15.0 s | 70 MiB |

With 128439 real source files (24074 folders, 1.8 GiB), one run each:

| Scenario | Before | Now |
| --- | --- | --- |
| First backup | 22.0 s | 4.9 s |
| Backup, unchanged | 1.1 s | 0.9 s |
| Backup reading every file (`--reread`) | 15.6 s | 2.7 s |
| Searching the text of every file | 2.4 s | 1.7 s |
| Restoring everything | 112.7 s | 8.7 s |
| `apeiron verify` | 2.4 s | 0.7 s |
| First push to a folder | 3.3 s | 3.1 s |

Apeiron has no `status` command; the status query of the vision is met by reading the history and by `sync --dry-run`, so the table measures those reads.

## 3. What the measurements changed

| Finding | Change |
| --- | --- |
| An unchanged backup read every file | A file whose size and time equal the last snapshot, and older than it, is not read ([CLI.md](CLI.md) §4); `--reread` reads all |
| A stopped push started again from nothing, as the remote's index was written only at the end | An index follows each pack, and objects are sent after what they refer to ([FORMAT.md](FORMAT.md) §15.5) |
| A stopped pull could fail on the next run, as it wrote objects before what they refer to | A pull writes in the same order as a push ([FORMAT.md](FORMAT.md) §15.5) |
| A transfer cannot resume inside a pack, so the vision's "at most 1 chunk" cannot hold | The target is now one pack ([DECISIONS.md](DECISIONS.md) ADR-041) |
| One thread read, compressed and wrote, so a first backup used one processor | Compression on several threads, one ordered writer ([DECISIONS.md](DECISIONS.md) ADR-066) |
| A restore waited for the disk after every file | On Linux, many files are synced at once ([DECISIONS.md](DECISIONS.md) ADR-066) |
| `verify` opened a pack again for every object | Each pack is read once, up to four at a time |
| Every object read made a new decompressor, whose memory is far larger than most objects | One for each thread |
| The list of objects took most of the memory of a short command | A sorted list of 56 bytes for each object |
| A push read the remote's index before it knew whether anything had changed | Refs are compared first ([FORMAT.md](FORMAT.md) §15.5) |
