#!/bin/sh
# rpm-requires.sh - print the RPM requirements of the files named on standard input,
# one per line: the shared libraries each ELF file links (DT_NEEDED) and the newest
# glibc symbol version it uses. package.sh hands it to cargo-generate-rpm
# (--auto-req), whose own search, based on ldd, would also list the libraries that
# those libraries link on the build system.
set -eu

while IFS= read -r file; do
  [ "$(head -c 4 "$file" | tr -d '\177')" = ELF ] || continue
  readelf -d "$file" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1()(64bit)/p'
  glibc=$(readelf -V "$file" | grep -o 'GLIBC_[0-9][0-9.]*' | sort -u -t. -k1,1 -k2,2n -k3,3n | tail -n 1)
  [ -z "$glibc" ] || echo "libc.so.6($glibc)(64bit)"
done | sort -u
