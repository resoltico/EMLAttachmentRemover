# Filesystem threat model

The supported user processes their own EML files in folders they own, with a
stable ordinary filesystem namespace. The tool protects originals, existing
email-copy outputs and complete-copy publication within that environment.

## Guarantees and mechanisms

- The tool opens originals read-only and makes no explicit metadata changes.
  Tests compare bytes and mtime after creation, refusals, cooperative stop
  and forced termination.
- On Windows a new copy retains the original’s `Zone.Identifier` download
  mark when the destination volume supports named streams. The tool stages the
  mark during Create, before publication. Check does not validate the mark.
  Create refuses the email if the mark cannot be read or
  written within the 64 KiB limit. A volume without named streams receives a
  copy without the mark. macOS quarantine metadata is outside this guarantee.
- Existing email-copy destinations are never replaced or modified. Identical bytes can be
  reported up to date after read-only byte and address verification. Different bytes,
  aliases and conflicting reservations are refused. Exclusive staging creation
  and no-replace publication protect a destination created by another normal run.
- A final copy name exposes complete prepared bytes. Staging bytes are independently
  verified and file-synchronized before publication. Namespace synchronization
  follows and has its own receipt. macOS and Linux publish with a no-replace
  rename relative to the held destination (`renameatx_np` or `renameat2`).
  Windows uses `NtSetInformationFile(FileRenameInformation)` on the held staging
  file and a destination directory handle verified against the held binding.
  The rename cannot replace an occupied name. A folder that does not support
  namespace synchronization can still receive a verified, file-synchronized
  copy. The report records the limitation. After power loss, the copy name or
  newly added mirror folders may disappear. A synchronization failure after
  publication still reports the published copy and requires checking.
- An explicitly named output root resolves its final link at admission.
  Destination edges beneath that root refuse links/reparse points. Unix uses held directory
  descriptors and no-follow relative operations. Windows uses reparse-aware opens,
  held file IDs and requested-directory address checks before path-based child
  operations. On local FAT32 and exFAT, Windows supplies a legacy file index
  instead of a 128-bit file ID. The tool scopes that index to the local volume
  GUID. A zero index qualifies only for the held directory at the exact local
  volume root. It refuses a missing or unusable identity and checks the requested
  directory and file against the held objects. A FAT directory-entry index
  can change when a file is moved. After the handle-based rename, the tool
  re-observes the held candidate and compares that identity with the final
  entry. If the identity cannot be read, it cannot verify the final address. Mirrored directories refuse existing
  non-directory edges.
- Observed source identity, size or mtime changes across a read cause refusal.
  Metadata comparison detects ordinary concurrent changes; it cannot identify
  every possible rewrite that preserves all observed metadata.
- Before writing, the tool walks upward from the held save folder and compares
  each ancestor with selected directory identities and directory identities found
  during discovery. Unix opens each parent relative to the held descriptor.
  Windows reopens parents from a handle-derived local volume GUID path or UNC
  share path and verifies the held directory identity. A matching identity or an
  unresolved save-folder ancestor blocks publication. An ancestor save folder is
  allowed. The planner reports when mirroring places copies inside the selected
  tree. Source/destination aliases are refused before writes.
- Check displays exact planned copy spellings and reports possible case and
  normalization aliases. Native rename decides final name occupancy. Within a
  run the first contender to publish wins, and another item that resolves to its
  identity is refused with the winner’s name. Two selected source folders may
  never share a mirror. Existing-copy durability qualification remains separate.
  Collection, native paths, source bytes, MIME structure and report storage
  have explicit resource bounds.
- Staging names are recognizable: `.emlattachmentremover-<random>.tmp`. Handled
  failures attempt owned-entry cleanup and report its result. Force kill, crash,
  uncertain addresses or power loss can leave residue. Earlier residue is never
  swept automatically; inspect it after processing has settled before removal.

Filesystem regression tests cover existing-winner preservation, links, aliases,
changed sources, no-replace publication and cleanup failures. Actual CLI subprocess
tests check completed-copy and original preservation across forced termination.

Current batch reports stay in bounded memory; they are not automatically written to disk. An outstanding explicit save retains its captured stream until settlement.

Report exports use a user-approved save path, including replacement approved by the
native save panel. Complete bytes are staged privately in the same folder and
file-synchronized before atomic rename. A failed write preserves any prior target;
a crash can leave an owned staging file. Directory-entry survival across power
loss is not promised. This report-save policy does not change the email processor’s collision
or original-preservation guarantees.

## Standalone rename evidence

The standalone no-replace probe observed no replacement or loss on APFS and
HFS+ in both case modes, Windows NTFS, FAT32, exFAT and SMB loopback, and Linux
ext-family storage and tmpfs. The macOS FAT32 and exFAT images returned
`ENOTSUP` for a new destination. Windows class 10 refused exact and case
aliases, preserved both distinct NFC and NFD spellings, and refused moving
its held directory. These probes test the rename primitive. ReFS, real remote
SMB, Windows publication after moving the held directory, and power-loss
behavior remain unverified by those probes.

## Excluded threats and limitations

Hostile concurrent local actors, other users changing the same folders, ACL
manipulation, reparse conversion races and administrator/root interference are
outside this model. Held-handle and identity checks serve ordinary ownership and
change detection; hostile namespace containment requires a different design.

An unreadable source subfolder does not block unrelated work when output ancestry
is verifiable. The directory is reported as a failed discovery item. An output
reached through a bind mount, second volume mount or directory hard link to an
alias inside that unreadable subtree may remain undetected. The comparison has
no identity observation for the nested alias.

Filesystem bugs and power-loss behavior beyond the platform's synchronization
semantics are outside the guarantee. Network filesystems can violate those
semantics without reporting an error. Native operations can block beyond a
cooperative stop request. Observed failures and synchronization/address limitations
remain explicit in results.

Check uses read-only observations to predict whether copies can be saved. macOS
can report an unsupported exclusive rename from volume attributes. Linux has no
read-only query for exclusive rename support. Unix checks mount write status
and directory permissions for the predicted first probe on each filesystem,
including the configured save folder when it can be used for publication.
macOS checks the right to add a file for
a probe or flat copy and the right to add a subdirectory for the next missing
mirror. Create enforces rights that Check cannot determine, including inherited
ACLs of missing directories and whether it can rename and remove private probe
entries. Unresolved probe or item cleanup blocks further writes in the
directory that holds the unresolved entry for the run. Other directories
remain eligible. Existing copies still go through read-only byte and address
checks, including in directories blocked for further writes. For missing
copies, Windows checks whether the volume is read-only and leaves ACL
enforcement to Create. Missing or inaccurate capability facts, including on
network filesystems, can limit this prediction. A known unsupported destination leaves
emails with missing copies unprocessed before MIME preparation. Create uses a private
publication probe when an eligible missing copy first needs a destination filesystem.
No-change sources trigger no write probes, staged writes or synchronization.
They make no claim on a copy name. The run can observe a missing copy at an
unsupported save folder before inspecting the email, and still checks an
explicit save root and protects observed source identities.

Retained HTML and text can contain unsafe content or remote references. MIME body
classification supplies neither HTML sanitization nor malware detection.
