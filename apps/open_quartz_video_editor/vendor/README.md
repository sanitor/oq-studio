# Studio media dependencies

These MIT-licensed source snapshots keep the Studio build reproducible while
explicit video-track selection is integrated across the media SDKs.

| Dependency | Upstream base | Patch commit |
| --- | --- | --- |
| OpenQuartz | `1dc9acd11e4494801460c4ec88fff9aa8c81e777` | `ee4a98c82fdde72092e6a4dc987c69a89e0b6d1c` |
| oq-media | `91cb49f3e3cd29dbce5dc72533d205323ccfc779` | `837e5bde0ad96122208b9de6a001f0f277aeace3` |

The local changes add container track selection to the precise hardware path
used by Studio preview and export. The vendored manifests let Studio resolve
both patched SDKs from this directory and continue to fetch inference from its
pinned upstream revision.
