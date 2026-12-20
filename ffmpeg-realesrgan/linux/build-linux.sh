#!/usr/bin/env bash
# Reproducible Linux build for RE4x's filter-only toolchain:
#   FFmpeg n9.0 + in-process realesrgan filter (ncnn Vulkan + bundled glslang).
#
# Tested on Ubuntu 24.04.3 LTS (WSL2, x86_64), gcc/g++ 13.3, cmake 3.28.3.
# No root privileges are needed:
#   - nasm, Vulkan headers, libx264.a, libz.a are fetched with `apt-get download`
#     and unpacked into a private sysroot under $RE4X_LINUX_BUILD/prefix/sysroot.
#   - ncnn (+ bundled glslang 11.0.0) is compiled as static archives from the
#     repo's tools/ncnn-src snapshot into $RE4X_LINUX_BUILD/ncnn-build.
#   - the FFmpeg tree is a pristine n9.0 archive (tools/ffmpeg-src HEAD = d32b387).
#
# Usage:
#   bash ffmpeg-realesrgan/linux/build-linux.sh [--rebuild-ncnn] [--stage]
#
#   --rebuild-ncnn  force a clean ncnn/glslang rebuild
#   --stage         also install to <repo>/tools/linux/ffmpeg (+ ffmpeg.sha256)
#
# Output: $RE4X_LINUX_OUT/ffmpeg (default ~/re4x-linux-build/out/ffmpeg).
# Windows tools/ (tools/ffmpeg.exe etc.) are never touched by this script.
#
# Overridable env vars: RE4X_REPO, RE4X_LINUX_BUILD, RE4X_FFMPEG_SRC,
#   RE4X_NCNN_SRC, RE4X_NCNN_BUILD, RE4X_DEBS_DIR, RE4X_LINUX_OUT, JOBS.
#
# First-run requirements: Ubuntu base tools (gcc, g++, cmake, make, pkg-config,
# git, tar, curl), the Ubuntu apt package lists, network access to Ubuntu mirrors,
# and the libvulkan1 runtime (libvulkan.so.1) present in /usr/lib/x86_64-linux-gnu.
# Only x86_64 Linux is tested.
set -euo pipefail

usage() {
    sed -n '2,30p' "$0" | sed 's/^# //; s/^#$//'
}

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
FILTER_SRC=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
REPO=${RE4X_REPO:-$(CDPATH= cd -- "$FILTER_SRC/.." && pwd)}
BUILD=${RE4X_LINUX_BUILD:-$HOME/re4x-linux-build}
PREFIX=$BUILD/prefix
SYS=$PREFIX/sysroot
DEBS=${RE4X_DEBS_DIR:-$BUILD/debs}
FFMPEG_SRC=${RE4X_FFMPEG_SRC:-$BUILD/src/ffmpeg}
NCNN_SRC=${RE4X_NCNN_SRC:-$BUILD/src/ncnn}
NCNN_BUILD=${RE4X_NCNN_BUILD:-$BUILD/ncnn-build}
NCNN_INSTALL=$PREFIX/ncnn-install
OUT=${RE4X_LINUX_OUT:-$BUILD/out}
LOGS=$BUILD/logs
JOBS=${JOBS:-$(nproc)}
REBUILD_NCNN=0
STAGE=0

for arg in "$@"; do
    case "$arg" in
        --rebuild-ncnn) REBUILD_NCNN=1 ;;
        --stage) STAGE=1 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "ERROR: unknown option '$arg' (try --help)" >&2; exit 2 ;;
    esac
done

if [ "$(uname -s)" != "Linux" ] || [ "$(uname -m)" != "x86_64" ]; then
    echo "ERROR: build-linux.sh is tested only on x86_64 Linux" >&2
    exit 1
fi
for tool in gcc g++ cmake make pkg-config apt-get dpkg-deb git tar find sha256sum nproc; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "ERROR: required host tool '$tool' not found" >&2
        exit 1
    fi
done

mkdir -p "$BUILD" "$PREFIX" "$DEBS" "$LOGS" "$OUT" "$BUILD/src"

# ── 1. Host dev packages without root ──────────────────────────────────────
need_deb() {
    local pkg=$1
    if ! compgen -G "$DEBS/${pkg}_*.deb" >/dev/null; then
        echo "== apt-get download $pkg (rootless; lands in $DEBS) =="
        ( cd "$DEBS" && apt-get download "$pkg" ) || {
            echo "ERROR: apt-get download $pkg failed; ensure apt lists are populated (sudo apt-get update)" >&2
            exit 1
        }
    fi
}
for pkg in nasm libvulkan-dev libx264-dev zlib1g-dev; do need_deb "$pkg"; done
for deb in "$DEBS"/nasm_*.deb "$DEBS"/libvulkan-dev_*.deb "$DEBS"/libx264-dev_*.deb "$DEBS"/zlib1g-dev_*.deb; do
    [ -f "$deb" ] || { echo "ERROR: missing downloaded package $deb" >&2; exit 1; }
    echo "== unpack $(basename "$deb") -> $SYS"
    dpkg-deb -x "$deb" "$SYS"
done

VULKAN_SONAME=/usr/lib/x86_64-linux-gnu/libvulkan.so.1
if [ ! -e "$VULKAN_SONAME" ]; then
    echo "ERROR: $VULKAN_SONAME not found (install Ubuntu package libvulkan1; it is present by default on WSLg images)" >&2
    exit 1
fi
mkdir -p "$PREFIX/lib"
# Link-time name for the system Vulkan loader (runtime DT_NEEDED is libvulkan.so.1).
ln -sfn "$VULKAN_SONAME" "$PREFIX/lib/libvulkan.so"

# Point the unpacked pkg-config files at our private sysroot.
PCD=$SYS/usr/lib/x86_64-linux-gnu/pkgconfig
for pc in x264.pc zlib.pc vulkan.pc; do
    if [ -f "$PCD/$pc" ]; then
        sed -i -E "s|^prefix=.*|prefix=$SYS/usr|; s|^exec_prefix=.*|exec_prefix=$SYS/usr|; s|^libdir=.*|libdir=$SYS/usr/lib/x86_64-linux-gnu|; s|^includedir=.*|includedir=$SYS/usr/include|" "$PCD/$pc"
    fi
done
# x264.pc ships an absolute /usr/lib Libs: line; redirect it to the static archive.
sed -i "s|-L/usr/lib/x86_64-linux-gnu -lx264|-L$SYS/usr/lib/x86_64-linux-gnu -lx264|" "$PCD/x264.pc"
export PATH="$SYS/usr/bin:$PATH"
export PKG_CONFIG_PATH="$PCD"
{
    echo "# host: $(. /etc/os-release 2>/dev/null && echo "$PRETTY_NAME") kernel $(uname -r) $(uname -m)"
    echo "# downloaded debs:"
    for deb in "$DEBS"/*.deb; do printf '#   %-12s %s  (%s)\n' "$(dpkg-deb -f "$deb" Package)" "$(dpkg-deb -f "$deb" Version)" "$(basename "$deb")"; done
    echo "# pkg-config:"
    for m in x264 zlib vulkan; do echo "#   $m $(pkg-config --modversion "$m")"; done
} > "$LOGS/deps-versions.txt"
cat "$LOGS/deps-versions.txt"

# ── 2. ncnn source + static Vulkan library ─────────────────────────────────
if [ ! -f "$NCNN_SRC/src/CMakeLists.txt" ] || [ ! -f "$NCNN_SRC/glslang/CMakeLists.txt" ]; then
    if [ ! -d "$REPO/tools/ncnn-src/src" ]; then
        echo "ERROR: ncnn source snapshot not found at $REPO/tools/ncnn-src" >&2
        echo "       (source comes from the RE+SPANV2 engine fork's engine/src/ncnn submodule; see tools/build_ncnn.sh)" >&2
        exit 1
    fi
    echo "== copying ncnn source snapshot (with bundled glslang) =="
    mkdir -p "$NCNN_SRC"
    tar -C "$REPO/tools/ncnn-src" -cf - . | tar -C "$NCNN_SRC" -xf -
fi

if [ "$REBUILD_NCNN" = 1 ] || [ ! -f "$NCNN_BUILD/src/libncnn.a" ]; then
    echo "== configuring ncnn (Vulkan ON, bundled glslang, static, no OpenMP) =="
    rm -rf "$NCNN_BUILD"
    cmake -S "$NCNN_SRC" -B "$NCNN_BUILD" -G "Unix Makefiles" \
        -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_INSTALL_PREFIX="$NCNN_INSTALL" \
        -DNCNN_VULKAN=ON \
        -DNCNN_SYSTEM_GLSLANG=OFF \
        -DVulkan_INCLUDE_DIR="$SYS/usr/include" \
        -DVulkan_LIBRARY="$VULKAN_SONAME" \
        -DNCNN_BUILD_TOOLS=OFF -DNCNN_BUILD_EXAMPLES=OFF -DNCNN_BUILD_BENCHMARK=OFF \
        -DNCNN_BUILD_TESTS=OFF -DNCNN_PYTHON=OFF -DNCNN_SHARED_LIB=OFF -DNCNN_OPENMP=OFF \
        > "$LOGS/ncnn-configure.log" 2>&1 || { tail -60 "$LOGS/ncnn-configure.log" >&2; echo "ERROR: ncnn configure failed" >&2; exit 1; }
    echo "== building ncnn + glslang (-j$JOBS) =="
    make -C "$NCNN_BUILD" -j"$JOBS" > "$LOGS/ncnn-build.log" 2>&1 || { tail -60 "$LOGS/ncnn-build.log" >&2; echo "ERROR: ncnn build failed" >&2; exit 1; }
fi
[ -f "$NCNN_BUILD/src/libncnn.a" ] || { echo "ERROR: $NCNN_BUILD/src/libncnn.a missing" >&2; exit 1; }
GLSLANG_LIB_DIRS=""
while IFS= read -r d; do GLSLANG_LIB_DIRS="$GLSLANG_LIB_DIRS -L$d"; done < <(find "$NCNN_BUILD/glslang" -name 'lib*.a' -printf '%h\n' | sort -u)
[ -n "$GLSLANG_LIB_DIRS" ] || { echo "ERROR: no glslang static libraries under $NCNN_BUILD/glslang" >&2; exit 1; }

# ── 3. Pristine FFmpeg n9.0 source tree ─────────────────────────────────────
if [ ! -f "$FFMPEG_SRC/configure" ]; then
    echo "== provisioning FFmpeg n9.0 source into $FFMPEG_SRC =="
    mkdir -p "$FFMPEG_SRC"
    if git -C "$REPO/tools/ffmpeg-src" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
        git -C "$REPO/tools/ffmpeg-src" archive --format=tar HEAD | tar -x -C "$FFMPEG_SRC"
    else
        command -v curl >/dev/null 2>&1 || { echo "ERROR: curl needed to fetch FFmpeg source (or set RE4X_FFMPEG_SRC)" >&2; exit 1; }
        curl -fsSL https://github.com/FFmpeg/FFmpeg/archive/refs/tags/n9.0.tar.gz | tar -xz -C "$FFMPEG_SRC" --strip-components=1
    fi
fi
[ -f "$FFMPEG_SRC/configure" ] || { echo "ERROR: FFmpeg source not found at $FFMPEG_SRC" >&2; exit 1; }
echo "== FFmpeg source: $(cat "$FFMPEG_SRC/RELEASE" 2>/dev/null || echo unknown) at $FFMPEG_SRC =="

# ── 4. Copy filter sources + idempotent registration ────────────────────────
echo "== copying vf_realesrgan.c / realesrgan_capi.* / realesrgan.* + shader headers =="
for f in vf_realesrgan.c realesrgan_capi.cpp realesrgan_capi.h realesrgan.cpp realesrgan.h; do
    cp -f "$FILTER_SRC/$f" "$FFMPEG_SRC/libavfilter/$f"
done
cp -f "$FILTER_SRC"/*.spv.hex.h "$FFMPEG_SRC/libavfilter/"
if ! grep -q 'ff_vf_realesrgan' "$FFMPEG_SRC/libavfilter/allfilters.c"; then
    sed -i '/extern const FFFilter ff_vf_realtime;/a extern const FFFilter ff_vf_realesrgan;' "$FFMPEG_SRC/libavfilter/allfilters.c"
fi
if ! grep -q 'CONFIG_REALESRGAN_FILTER' "$FFMPEG_SRC/libavfilter/Makefile"; then
    sed -i '/^OBJS-\$(CONFIG_DNN_PROCESSING_FILTER)/a OBJS-$(CONFIG_REALESRGAN_FILTER)           += vf_realesrgan.o realesrgan_capi.o realesrgan.o' "$FFMPEG_SRC/libavfilter/Makefile"
fi
if ! grep -q '^realesrgan_filter_deps=' "$FFMPEG_SRC/configure"; then
    sed -i '/^scale_filter_deps="swscale"$/a realesrgan_filter_deps="swscale"' "$FFMPEG_SRC/configure"
fi

# ── 5. Configure + build FFmpeg ─────────────────────────────────────────────
cd "$FFMPEG_SRC"
if [ -f config.mak ]; then make distclean >/dev/null 2>&1 || true; fi
echo "== configuring FFmpeg n9.0 (whitelist + realesrgan filter + static ncnn) =="
./configure --prefix="$NCNN_INSTALL-ffmpeg" \
    --disable-everything --disable-network --disable-autodetect \
    --disable-doc --disable-debug --disable-ffplay --disable-ffprobe \
    --enable-ffmpeg --enable-static --disable-shared --enable-small \
    --enable-gpl --enable-libx264 --enable-zlib --enable-swscale \
    --pkg-config-flags=--static \
    --extra-ldflags="-static-libgcc -static-libstdc++" \
    --enable-protocol=file,pipe \
    --enable-demuxer=image2,mov,matroska,avi \
    --enable-muxer=image2,mp4,mov,gif \
    --enable-decoder=mjpeg,png,bmp,webp,tiff,h264,hevc,mpeg4,vp8,vp9 \
    --enable-encoder=libx264,mjpeg,png,gif \
    --enable-filter=scale,crop,blend,pad,split,fps,palettegen,paletteuse,realesrgan \
    --enable-parser=h264,hevc,mpeg4,vp8,vp9,aac,mp3 \
    --extra-cflags="-I$NCNN_SRC/src -I$NCNN_BUILD/src -I$SYS/usr/include" \
    --extra-cxxflags="-I$NCNN_SRC/src -I$NCNN_BUILD/src -I$SYS/usr/include" \
    --extra-ldflags="-L$NCNN_BUILD/src$GLSLANG_LIB_DIRS -L$PREFIX/lib -L$SYS/usr/lib/x86_64-linux-gnu -static-libgcc -static-libstdc++" \
    --extra-libs="-Wl,--start-group -lncnn -lglslang -lSPIRV -lMachineIndependent -lGenericCodeGen -lOSDependent -lOGLCompiler -Wl,--end-group -lvulkan -lstdc++ -lpthread -lm -ldl" \
    > "$LOGS/ffmpeg-configure.log" 2>&1 || { tail -80 "$LOGS/ffmpeg-configure.log" >&2; echo "ERROR: FFmpeg configure failed" >&2; exit 1; }
echo "== building FFmpeg (-j$JOBS) =="
make -j"$JOBS" all > "$LOGS/ffmpeg-build.log" 2>&1 || { grep -nE 'error:|Error [0-9]|undefined reference' "$LOGS/ffmpeg-build.log" | head -30 >&2 || true; tail -40 "$LOGS/ffmpeg-build.log" >&2; echo "ERROR: FFmpeg build failed" >&2; exit 1; }
[ -x "$FFMPEG_SRC/ffmpeg" ] || { echo "ERROR: FFmpeg build produced no ffmpeg binary" >&2; exit 1; }

# ── 6. Output + sanity + optional staging ───────────────────────────────────
install -m 0755 "$FFMPEG_SRC/ffmpeg" "$OUT/ffmpeg"
if ! "$OUT/ffmpeg" -hide_banner -filters 2>&1 | grep -Eq '[[:space:]]realesrgan[[:space:]]'; then
    echo "ERROR: built ffmpeg does not register the realesrgan filter" >&2
    exit 1
fi
SHA=$(sha256sum "$OUT/ffmpeg" | awk '{print $1}')
SIZE=$(stat -c%s "$OUT/ffmpeg")
printf '%s  %s\n' "$SHA" "$OUT/ffmpeg" > "$OUT/ffmpeg.sha256"
echo "=== built: $OUT/ffmpeg ($SIZE bytes, sha256 $SHA) ==="
"$OUT/ffmpeg" -hide_banner -filters 2>&1 | grep -E '[[:space:]]realesrgan[[:space:]]' || true
ldd "$OUT/ffmpeg" || true
if [ "$STAGE" = 1 ]; then
    DEST=$REPO/tools/linux
    mkdir -p "$DEST"
    install -m 0755 "$OUT/ffmpeg" "$DEST/ffmpeg"
    ( cd "$DEST" && printf '%s  ffmpeg\n' "$SHA" > ffmpeg.sha256 && sha256sum -c ffmpeg.sha256 )
    echo "=== staged: $DEST/ffmpeg (+ ffmpeg.sha256) ==="
fi
echo "logs: $LOGS/{deps-versions.txt,ncnn-configure.log,ncnn-build.log,ffmpeg-configure.log,ffmpeg-build.log}"
