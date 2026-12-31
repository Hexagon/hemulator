---
title: "Package Format"
seo_title: "The .hemupack Package Format of Hemulator"
description: "The .hemupack format: a zip archive with a Hemulator project, its disks, discs and cartridges, and the rules that readers and writers follow."
parent: "Developer Manual"
nav_order: 4
---

# Package Format (.hemupack)

A package is one file with a project and all files it needs. This page defines the format. How to use packages is in the [user manual](../user/configuration.md#packages-hemupack), and the code is in [`package.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/frontend/common/src/package.rs).

A package is only a container. Hemulator never runs one or writes to it: it is unpacked to a folder with an ordinary project, and exported again as a new file.

## Contents

A package is a zip archive. The files in it are stored or compressed with deflate; no other method is allowed. Large files use the 64-bit form of zip.

```
Name.hemupack
├── hemupack.json
├── My PC.hemu
├── My PC.img
├── Game/
│   ├── Game.cue
│   └── Track 1.bin
└── files/
    └── README.TXT
```

| Name | What it is |
| --- | --- |
| `hemupack.json` | Describes the package, see below. Required |
| A `.hemu` file in the root | The [project](../user/configuration.md#mount-points-and-project-files), named by `hemupack.json`. Its mounts are paths in the package |
| Other files | Whatever the mounts lead to. The places and names are up to the writer |
| `saves/` | Reserved for save states. Not used yet |

`hemupack.json`:

```json
{
  "format": 1,
  "requires": [],
  "made_by": "0.0.46",
  "project": "My PC.hemu",
  "left_out": ["bios.bin"]
}
```

| Field | Meaning |
| --- | --- |
| `format` | Number of the container format, see [Compatibility](#compatibility) |
| `requires` | Names of what a reader must know to open the package. Empty or left out if there is nothing |
| `made_by` | Version of Hemulator, for people. Readers do not use it |
| `project` | File name of the project |
| `left_out` | Files that mounts lead to but that are not in the package, for the user to add |

Names in `requires`:

| Name | Meaning |
| --- | --- |
| `chd` | A disc is a CHD file, also one that is not in a drive. A reader that does not know them would take it for an ISO |
| `machine-type` | The machine is of a type that decides its hardware, such as `machine_type` of the PC. A reader that does not know the setting would build another machine |
| `pc-engine-disc` | A PC Engine with a disc or a system card. A reader that does not know them has no place for the files |
| `pc-monochrome-video` | A PC whose `video_mode` is `MDA` or `Hercules`. A reader that does not know them would put in a CGA |

## Rules for Names

- Relative to the package, with `/` between folders. No empty parts, `.` or `..`
- Valid on Windows, Linux and macOS: no control characters or `< > : " / \ | ? *`, no dot or space at the end, and no device names such as `NUL` or `COM1`
- Unique without regard to upper and lower case
- UTF-8

## Mounts

- A mount leads to a file in the package. Two mounts can lead to the same file
- The second hard disk of the PC can also lead to a folder, whose files are then all part of the package
- A mount for a CUE sheet also brings the files that the sheet names. They are in the same folder as the sheet
- A file in a folder brings everything in the outermost folder, so that nothing is lost if the reader does not know which files belong together. Hemulator uses this for the other disks of a game: they are in one folder with the disk that is in the drive
- A file can be missing if `left_out` names it. Hemulator does that with the ROMs of a machine, such as a BIOS. The mount then says which name the user should give the file

## Reading a Package

Packages come from strangers, so a reader checks all of this before it writes anything:

1. It knows the `format`, everything in `requires`, the version of the project, the system and the type of the machine
2. The project exists, and so does everything that its mounts lead to, by the rules above. A mount that leads out of the package is refused, not ignored: it could give a stranger's machine a folder of the user as a disk
3. No file is a symbolic link, there are at most 100,000 files, and they are at most 512 GB when unpacked. Up to v0.0.46 the limit was 16 GB, so those versions refuse a larger package

Hemulator sets the limits in point 3. Only the project and the files it leads to are unpacked.

## Compatibility

**A package from any released version of Hemulator opens in every later version**, with the same machine and the same files. That is a promise to those who keep their work in packages, whatever systems and machine types Hemulator gets.

These rules keep it:

- **The layout is general.** Nothing in it is about a system. A new system, a machine with other drives or an image format with several files is only other names in the project and other files beside it
- **What a reader must know is in `requires`.** When something is added that an older version would misread or lose, it gets a name, and the packages that use it list the name. All other packages still open in older versions
- **What a reader does not know, it ignores**: other fields in `hemupack.json` and in the project, and files that nothing refers to
- **The state of a machine is a file with a mount.** What a machine keeps when it is off, such as the settings of its firmware, is a file like a disk
- **Names are kept.** Systems, mounts, settings and their values are known by the names they had, also after they get new ones
- **A setting that is not in the project** gives what Hemulator did before the setting existed, and not what a new machine gets
- **Limits are only raised.** The number and size of files that a reader accepts are not part of the format

Save states are the exception: they belong to a version of the emulated machine and can stop working. The rest of the package must still open.

`format` is only raised for another container. An older version refuses a newer one, and also a newer version of the project, and asks the user to update.

| Format | Since | Changes |
| --- | --- | --- |
| 1 | 0.0.46 | First format |

The files in [`tests/packages`](https://github.com/Hexagon/hemulator/tree/main/crates/frontend/gui/tests/packages) are tested with every change: packages from earlier versions with what is in them, and all names that a project can contain. The packages only have generated files.
