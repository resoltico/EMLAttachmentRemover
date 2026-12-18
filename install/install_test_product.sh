#!/bin/bash
# SPDX-License-Identifier: AGPL-3.0-only
set -euo pipefail

case "$1" in
    smoke)
        :
        ;;
    macos-compatibility)
        :
        ;;
    *)
        printf 'Unknown product installer fixture: %s\n' "$1" >&2
        exit 2
        ;;
esac
