#!/usr/bin/env bash
set -euo pipefail
R=$(cd "$(dirname "$0")" && pwd); mkdir -p "$R/out"
CC=${CC:-cc}; flags=(-std=c11 -O2 -Wall -Wextra -Werror -pedantic -I"$R/src")
"$CC" "${flags[@]}" "$R/src/pcm_wire.c" "$R/src/pcm_service.c" "$R/tests/core_test.c" -o "$R/out/core_test"
"$R/out/core_test"
"$CC" -DPCM_HOST_TEST "${flags[@]}" "$R/src/pcm_wire.c" "$R/src/pcm_service.c" "$R/src/main.c" -o "$R/out/wing-native-pcm-service-host"
python3 -B "$R/tests/startup_host.py"
python3 -B "$R/tests/paced_host.py"
"$CC" -DPCM_HOST_TEST -DWING_AUDIO_SCOPED_PAIR=1 "${flags[@]}" "$R/src/pcm_wire.c" "$R/src/pcm_service.c" "$R/src/main.c" -o "$R/out/wing-pair-host"
python3 -B "$R/tests/scoped_pair_host.py"
