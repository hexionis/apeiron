> **Türkçe:** [CONSISTENT.tr.md](CONSISTENT.tr.md)

# Application-Consistent Backups

> **Status: Done.** A backup of a running database or a busy disk can catch files halfway through a change. `apeiron backup --source` backs up a database dump, a read-only snapshot of a file system or the content of a container volume instead, each made at one moment by the system's own program. The decision behind it is ADR-059 ([DECISIONS.md](DECISIONS.md)).

## 1. Command

```bash
apeiron backup --source postgres:shop                 # into postgres/shop
apeiron backup --source btrfs:/srv/photos --ref photos
apeiron backup --source docker:pgdata --pause
```

`apeiron backup --source <kind>:<target> [--ref <name>] [--pause]` takes the place of a folder. Without `--ref` the snapshot goes to `<kind>/<name>`, such as `postgres/shop`. A job of the background service does the same with `source = "<kind>:<target>"` instead of `folder`, and `pause = true` ([DAEMON.md](DAEMON.md) §3); a tenant's jobs cannot, since they would run programs on the server. Whatever was made for the backup is removed after it, also when it fails.

## 2. Sources

| Source | What is backed up | Made by | Needs | Tried |
| --- | --- | --- | --- | --- |
| `postgres:<database or connection>` | A plain SQL dump, `<database>.sql` | `pg_dump`, which reads one snapshot of the database | The password from `PGPASSWORD` or `~/.pgpass`; `pg_dump` at least as new as the server | Yes, PostgreSQL 17 |
| `mysql:<database>` | A plain SQL dump, `<database>.sql` | `mysqldump` or `mariadb-dump` with `--single-transaction` | The password from `~/.my.cnf` or `MYSQL_PWD`; the rights `SELECT`, `SHOW VIEW`, `TRIGGER` and `EVENT` on the database, and `SHOW_ROUTINE`, without which procedures and functions are left out without a word | Yes, MySQL 8.0 |
| `mongodb:<database or connection string>` | A folder per database with a BSON file per collection, not compressed; a connection string without a database dumps them all | `mongodump`; each collection is read at one moment | The user and password in the connection string; the MongoDB Database Tools | Yes, MongoDB 8.0 |
| `btrfs:<subvolume>` | A read-only snapshot, made beside the subvolume | `btrfs subvolume snapshot -r` | A subvolume; deleting the snapshot needs root, or else it is made writable and removed by its owner | Yes |
| `zfs:<dataset>` | The snapshot of this dataset, not of those below it, read through `.zfs/snapshot`; mounted for the backup if the dataset is not mounted or its mount point is `legacy` | `zfs snapshot`, `zfs destroy`, `mount` | The rights `snapshot`, `destroy` and `mount` on the dataset (`zfs allow`) or root; root for one that has to be mounted | Yes, OpenZFS 2.2 |
| `lvm:<group>/<volume>` | A snapshot volume of a tenth of the origin, mounted read-only | `lvcreate --snapshot`, `mount`, `lvremove` | Root and room in the volume group. If more than that tenth changes during the backup, LVM drops the snapshot, and the backup fails and says that it is incomplete | Yes, ext4 and XFS |
| `docker:<volume>` | The volume as a tar archive, imported (CLI.md §4.2) | A `busybox` container that mounts it read-only | Docker; `--pause` pauses the containers using the volume while it is read | Yes |
| `kubernetes:<namespace>/<claim>` | The persistent volume as a tar archive, imported | A helper pod with the claim mounted read-only, removed afterwards | `kubectl` with rights to run pods; a claim of one node can be read only where that node can run the pod; a namespace that enforces the `restricted` pod security standard refuses the pod, which reads as root | Yes, k3s 1.37 |
| `vss:<folder>` | The folder in a Volume Shadow Copy of its drive | Windows' shadow copy service through PowerShell | Administrator rights | No |

A dump of plain SQL changes little from day to day, so its chunks deduplicate (FORMAT.md §7); a compressed dump would be new each time. Dumps and archives are written into the repository's `tmp/` folder, which needs room for one of them.

## 3. Not part of this work item

| Item | Where |
| --- | --- |
| Restoring into a database | Restore the dump and load it with `psql`, `mysql` or `mongorestore`, as for any dump |
| Other databases, such as Redis or SQLite | Later; a job can back up the folder a dump program writes |
| Trying `vss` on a real system | With its first users |

## 4. Crates

| Crate | Role | Status |
| --- | --- | --- |
| `apeiron-daemon` | `sources`: preparing and removing each source | Done |
| `apeiron-cli` | `apeiron backup --source` | Done |
