# Security

## Reporting a vulnerability

Please report security problems privately through
[GitHub's private vulnerability reporting](https://github.com/kuopinghsu/OxideMerge/security/advisories/new),
not in a public issue. Include the version (`oxidemerge --version`), the system, and the
steps or files that show the problem. Fixes are released as a new patch version; see
[CHANGELOG.md](CHANGELOG.md).

Only the latest release gets security fixes.

## What OxideMerge trusts

OxideMerge runs with your permissions and reads and writes the files you open. It treats
the following as **untrusted** and handles them without running anything they contain:

- **Files and folders you compare**, including their names. Compares only read them;
  nothing is written until you save, copy, delete or merge, and folder merges re-check
  every file before changing it (see the user guide).
- **Archives** (zip, tar, 7z, rar) are extracted to a private temporary folder. RAR archives
  are read with the UnRAR library, compiled in, and are never written. Entries that
  would land outside it are skipped, and so are links that point outside the archive. An
  archive that unpacks to more than 8 GB or 500,000 files is refused. Edits are written
  back only into the archive they were extracted from (and, for an archive nested in
  another, into the archives it came from), never next to it; signed packages and archives
  nested in them stay read-only.
- **SFTP and FTP servers** you fetch from. An SFTP server's host key is checked before any
  password or key is sent: against your `~/.ssh/known_hosts` and OxideMerge's own `known_hosts` file
  next to its settings, matching host patterns and hashed names as `ssh` does. A key that
  differs from the one OxideMerge remembered, or from one of the same type in
  `~/.ssh/known_hosts`, or that `~/.ssh/known_hosts` marks `@revoked`, stops the connection;
  a new server's fingerprint must be confirmed before it is trusted; a host certificate is
  trusted only when a `@cert-authority` line names its authority for the server, its
  signature checks out (Ed25519, ECDSA P-256/P-384, or RSA with SHA-2; SHA-1 and others are
  refused), it names the server, it is valid now and it has no critical options, and else
  its key is checked as a plain host key; and a `known_hosts` file, or a line in it for a key
  type that is checked, that can't be read stops every connection. Every jump host a
  connection goes through (`ProxyJump` in `~/.ssh/config`) has its key checked the same way
  before anything is sent to it. A `ProxyCommand` from `~/.ssh/config` is run as `ssh` would
  run it, by the shell, so a configuration file is trusted like a script. The user's file,
  and every file an `Include` names, is read only when no other account can write it, as
  OpenSSH requires: on macOS and Linux the owner is you or root and neither the group nor
  anyone else can write it; on Windows the owner is you, Administrators, or SYSTEM, and no
  other account has a write entry in the file's access list (a missing access list, which
  would allow everyone, is refused). The check is of the file already opened. The system
  file (`/etc/ssh/ssh_config`, or `ProgramData\ssh\ssh_config` on Windows) is not checked
  that way. A file that fails is not read, so its command does not run. As with OpenSSH, a
  host or user name holding characters the shell would act on, or starting with `-`, is
  refused before the command runs. Questions a server asks while signing in are shown with
  the server's name and without terminal control characters, answers are not echoed unless
  the server says they may be, terminal echo is turned back on if the program is
  interrupted or stopped while asking, and answers are overwritten once sent. A password
  the server refused is never sent again, and an encrypted key with its `.pub` file beside it
  has its passphrase asked for only after the server has said it would take that key. Fetched names are checked to be plain file names before anything
  is written, and a fetch is limited in size, file count and depth. Before writing, an upload checks that the
  file's size and modification time (or, where the server gives no time, its contents) still
  match what was fetched. Over SFTP it writes a staged copy beside the file, gives it the
  original's owner, group and permissions, reads it back to compare it with what was sent,
  checks the original once more, and only then renames it into place. On servers without an
  overwriting rename (OpenSSH's protocol version 3), the original is first renamed aside, so
  for a moment the file is missing. The replacement is not atomic in that case, but the file
  is never partial. A replacement does not keep access-control lists or hard links, which
  SFTP cannot show. OxideMerge writes in place instead when the user asks
  (*Save remote files in place*), over FTP, and when ownership or permissions cannot be kept.
  An interrupted in-place write can leave partial contents; it is reported, and saving again
  finishes it. When a connection drops mid-rename, the error names the files left on the
  server instead of claiming a rollback. Temporary names hold only the file's name, the
  process id and a time, never the user or server. Passwords and passphrases stay in memory only, and are overwritten when no
  longer needed. An FTPS server's certificate is checked before the password is sent, either
  against the bundled certificate authorities or against the certificate the user confirmed
  and pinned in `known_certs` next to the settings; a changed pin, or a server that offers no
  TLS, stops the connection. A client certificate's private key is read from the file named
  and kept in memory only. Plain FTP is unencrypted, and the dialog says so. Passive FTP data
  connections always go to the address the sign-in reached, whatever a `PASV` reply names;
  in active mode, a data connection is accepted only from that address, and active mode is
  refused through a proxy. A proxy password is read from the dialog or the
  `OXIDEMERGE_PROXY_PASSWORD` environment variable (removed at startup), never from a proxy
  address on the command line or in a job, and is left out of error messages and the
  remembered connection. Writing a remote folder back checks each file on the server before
  overwriting or deleting it, and writes nothing when its local copy cannot be read in full,
  so what could not be read is never deleted on the server. On the command line and in job
  files, a password in a server address is refused (it would be visible to others); it is
  read from the `OXIDEMERGE_REMOTE_PASSWORD` environment variable instead, which is removed
  at startup so programs OxideMerge starts do not inherit it, and an untrusted server is
  trusted only with `--trust-fingerprint` naming its exact fingerprint.
- **Web pages.** OxideMerge downloads the pages itself and never hands them to a browser,
  so their scripts never run. Such a web page may not load local files, and only a page on
  this computer or a private network may load resources from one or redirect to one.
  Responses are limited in size, count and time (see the user guide); the size counts what
  a compressed response unpacks to. Resource tree downloads are written only inside the
  folder you chose, whatever the addresses contain. A local page may load files from this
  computer, but not from another one (`file://host/share`).
- **Reports.** Every file name, path and line written into an HTML report, slideshow or
  XML report is escaped. Slideshows run only their own embedded script.
- **Recovery snapshots** (off by default; *Keep unsaved work for recovery*): while on, the
  text of unsaved edits is written to the `recovery` folder in the configuration folder,
  created readable by you only on Linux and macOS, and deleted at a normal exit. Restoring
  one only puts the text back in the tabs, unsaved; it never writes a compared file. A
  snapshot is read as data, and one from a later format is not restored. A single
  comparison can be left out with *Keep for recovery* in its tab's context menu; from the
  next snapshot on, its text is no longer written.
- **Programs, firmware images and linker maps** given to `--firmware` or listed in the Outline: their
  headers are read, and nothing in them is run. A size, count or offset that does not fit the file is
  refused rather than followed.
- **Semantic and table profiles, JSON Schemas and policy files** hold data only: they name no command
  and no address to load. A reference in a schema to anything outside the file is not followed, and
  their regular expressions run in time proportional to the text. A workbook's formulas are compared as
  text and never calculated.
- **Language packs** added to a `Languages` folder: only text for known messages is used,
  and a translation that drops or adds a `{placeholder}` is replaced by the English text.

The following are **trusted**, because they configure what OxideMerge runs:

- **Your settings** (`config.json` in the configuration folder, or `oxidemerge.json` for
  portable use), including **unpacker plugins**: their command lines are run by the system
  shell. On Linux and macOS, file names are passed to the shell as arguments, never as
  part of the command, so a file name can't run commands. On Windows the command line
  names the path as an environment variable in double quotes (`"%OXIDEMERGE_FILE%"`): in
  quotes nothing in a Windows file name is special, and the name can't contain a quote to
  end them. Quotes written around `${file}` are dropped, as they would pair with these and
  leave the path unquoted.
- **Your own and the system Git configuration**, including checkout and smudge filters.
  When OxideMerge reads a Git revision, the filters defined there run with your
  permissions, and may access the network. The filters a repository defines in its own
  configuration do not run: OxideMerge clears them, except Git LFS, which it runs as
  `git-lfs` when that is installed, with downloads turned off, so a file missing from the
  local LFS store shows as its pointer. For every `git` it starts, OxideMerge also turns off
  hooks, the file system monitor, askpass and SSH commands, credential helpers and signing
  programs, and allows no transport, so a repository's configuration cannot run them and Git
  does not connect to a server. Attribute conversions (`text`, `eol`, `ident`,
  `working-tree-encoding`) still apply. A revision that starts with `-` is refused.
- **Mercurial, Subversion and Perforce configuration**, when you compare with a revision or
  compare two revisions: Mercurial reads the repository's `.hg/hgrc`, whose hooks,
  extensions and decode filters can run commands and access the network. Subversion reads
  its own configuration and follows the `svn:externals` of the revision, which can name
  other repositories. A tag or branch given as a place in the repository, such as `^/tags/1.0`, must be
  in the repository of the working copy, so a project or job file cannot point `svn`, and the sign-in
  it has stored, at another server. Perforce reads its own settings (`p4 set`, and `P4CONFIG` files above
  the folder it runs in). `svn` runs with `--non-interactive`, and OxideMerge sets
  `SVN_SSH` to `ssh -o BatchMode=yes` when you have not set it, so ssh does not ask for a
  password; an `SVN_SSH` or tunnel of your own may still ask on the terminal. None of these
  tools is given a password: they use only the sign-ins they have stored. The list of
  recent revisions, which *Compare with revision* reads by itself while you type a path,
  tells Mercurial to skip the repository's `.hg/hgrc` (Mercurial 5.4 or later), so browsing
  to a downloaded repository runs nothing from it. Only clicking *Compare* reads the
  repository with its configuration.
- **Compare rules and filter files** in the configuration folder.
- **Project files** (`.oxmproj`, `.winmerge`) only name paths and compare options; they
  can't name commands.
- **Job files** (`.oxjob`) name paths and compare or sync fields only. Path strings may
  expand `${env:NAME}` and `${input:NAME}` (`OXIDEMERGE_INPUT_NAME`, then `NAME`); nothing
  else is expanded, and a job never names a shell command.

OxideMerge also starts `git` for Git revisions and conflict files, `git-lfs version` to
find Git LFS, `svn`, `hg` and `p4` for Subversion, Mercurial and Perforce revisions
(Perforce runs only `p4 where`, `p4 files`, `p4 print` and `p4 info`), `locale` on Unix systems other
than macOS to find a UTF-8 locale for `svn`,
and the system's file opener when you choose *Open with associated application* or *Show
in file manager*. On Windows files are opened through the shell's file associations, and
Explorer gets the path to show in quotes; neither goes through `cmd`.

Revisions are copied to the system temporary folder (folders named `oxidemerge-rev-…` and
similar). Links in a copy that point outside it are removed, and a copy is limited to 8 GB
and 500,000 files. The files of a compare of two revisions are marked read-only. A copy is
deleted when its comparison closes, or, when the command line opened it, when OxideMerge
exits; after a crash it stays in the temporary folder.

OxideMerge has no application telemetry. Its own downloads are for the web addresses you
compare and the resources those pages name. Filters from your own or the system Git
configuration, Mercurial extensions, Subversion externals and unpacker commands can also
access the network under their own configuration.

## Dependencies

[`deny.toml`](deny.toml) lists the licenses that may be shipped and the security
advisories that were reviewed and accepted, with the reason each one does not affect
OxideMerge. An advisory that has a fixed release is closed by upgrading; it is not added
to that list. `serde_json` is kept at 1.0.157 or newer, which closes RUSTSEC-2026-0649
and RUSTSEC-2026-0650, and `rustix` 1.x at 1.1.6 or newer, which closes RUSTSEC-2026-0486.
The locked Linux D-Bus dependency `zbus` is updated to 5.19.2, the fixed 5.x release
for RUSTSEC-2026-0724 and RUSTSEC-2026-0740, and `zvariant` to 5.15.2 for RUSTSEC-2026-0741;
this keeps the existing file dialog and accessibility libraries.
Advisories for unmaintained and unsound crates count for every dependency, also for those
that only other crates use.

[cargo-deny](https://github.com/EmbarkStudios/cargo-deny) checks those licenses, bans,
sources and advisories every day, and again on a release tag. A new advisory fails the
daily run and a release. A run started by hand warns instead, and pull requests are not
checked. To check locally:

```sh
cargo install cargo-deny --locked
make deny
```

`make ci` runs this after the type check, Clippy and the tests.
