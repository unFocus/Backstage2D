#!/usr/bin/env bash
# Makes Backstage2D.app, with the editor, the stage, the player, and the GTK
# they need, and zips it. For Apple Silicon, ad-hoc signed: other Macs block a
# downloaded copy until it's allowed in System Settings > Privacy & Security.
#
#   brew install gtk4 pkgconf adwaita-icon-theme librsvg
#   scripts/bundle-macos.sh [out-dir]        (default: target/macos)
#
# The app is made afresh each time, in a new folder inside out-dir, whose path
# is printed last.
#
# Homebrew's libraries are built for the macOS they're installed on, and the
# app needs that one or later (LSMinimumSystemVersion says which).
set -euo pipefail
cd "$(dirname "$0")/.."

fail() { echo "error: $*" >&2; exit 1; }
step() { printf '\n==> %s\n' "$*"; }

[[ "$(uname -sm)" == "Darwin arm64" ]] || fail "this needs a Mac with Apple Silicon"
brew=$(brew --prefix)
for formula in gtk4 adwaita-icon-theme librsvg; do
    [[ -d "$brew/opt/$formula" ]] || fail "$formula is missing: brew install $formula"
done

programs=(backstage_tools backstage_stage backstage_player)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
mkdir -p "${1:-target/macos}"
out=$(mktemp -d "${1:-target/macos}/$version-XXXXXX")
app="$out/Backstage2D.app"
contents="$app/Contents"

# Games made with this editor get the engine from GitHub at this commit: this
# checkout won't be on their machines.
if [[ -z "${BACKSTAGE_ENGINE_REV:-}" ]]; then
    BACKSTAGE_ENGINE_REV=$(git rev-parse HEAD)
    if [[ -n "$(git status --porcelain --untracked-files=no)" || -z "$(git branch -r --contains HEAD)" ]]; then
        echo "warning: this checkout has changes that aren't pushed. Games made with this editor won't" >&2
        echo "have them, and won't build if the commit isn't on GitHub." >&2
    fi
fi
export BACKSTAGE_ENGINE_REV

step "building the editor, stage, and player ($version, engine $BACKSTAGE_ENGINE_REV)"
# The paths of the bundled libraries are written over Homebrew's, and may be
# longer.
export CARGO_TARGET_AARCH64_APPLE_DARWIN_RUSTFLAGS="-C link-arg=-Wl,-headerpad_max_install_names"
# Named, so that no setting of the user's puts the programs elsewhere.
target=aarch64-apple-darwin
target_dir=${CARGO_TARGET_DIR:-target}
cargo build --release --locked --target "$target" --target-dir "$target_dir" \
    -p backstage_tools -p backstage_stage -p backstage_player

mkdir -p "$contents/MacOS" "$contents/Frameworks" "$contents/Resources"
for program in "${programs[@]}"; do
    cp "$target_dir/$target/release/$program" "$contents/MacOS/"
done

step "bundling libraries"
# The libraries a Mach-O file names, but not the system's.
needs() {
    otool -L "$1" | awk 'NR > 1 { print $1 }' | grep -v -e '^/usr/lib/' -e '^/System/' || true
}
# Where the library that `$2` (originally at `$1`) names as `$3` is.
find_library() {
    local name=${3##*/} dir
    case "$3" in
        /*) echo "$3" ;;
        *)
            for dir in "$(dirname "$1")" "$brew/lib"; do
                [[ -e "$dir/$name" ]] && { echo "$dir/$name"; return; }
            done
            fail "$2 needs $3, which isn't in Homebrew's libraries"
            ;;
    esac
}
formulas=()
# Copies what `$2` (originally at `$1`) needs into Frameworks, and points it there.
bundle_libraries() {
    local original=$1 copy=$2 need name source real
    while read -r need; do
        name=${need##*/}
        [[ -n "$need" && "$name" != "$(basename "$copy")" ]] || continue
        source=$(find_library "$original" "$copy" "$need")
        install_name_tool -change "$need" "@executable_path/../Frameworks/$name" "$copy" 2>/dev/null
        [[ -e "$contents/Frameworks/$name" ]] && continue
        real=$(realpath "$source")
        cp "$real" "$contents/Frameworks/$name"
        chmod u+w "$contents/Frameworks/$name"
        install_name_tool -id "@executable_path/../Frameworks/$name" "$contents/Frameworks/$name" 2>/dev/null
        # Where it was built to look for others.
        while read -r rpath; do
            [[ -z "$rpath" ]] ||
                install_name_tool -delete_rpath "$rpath" "$contents/Frameworks/$name" 2>/dev/null
        done < <(otool -l "$contents/Frameworks/$name" | awk '/LC_RPATH/ { found = 1 } found && $1 == "path" { print $2; found = 0 }')
        # /opt/homebrew/Cellar/<formula>/<version>/…
        if [[ "$real" == "$brew/Cellar/"* ]]; then
            formulas+=("$(echo "${real#"$brew/Cellar/"}" | cut -d/ -f1)")
        fi
        bundle_libraries "$real" "$contents/Frameworks/$name"
    done < <(needs "$copy")
}
for program in "${programs[@]}"; do
    bundle_libraries "$contents/MacOS/$program" "$contents/MacOS/$program"
done

step "bundling GTK's settings and icons"
share="$contents/Resources/share"
schemas=$(mktemp -d)
mkdir -p "$share/glib-2.0/schemas" "$share/icons/Adwaita"
cp "$brew"/opt/gtk4/share/glib-2.0/schemas/*.xml "$schemas/"
"$brew/opt/glib/bin/glib-compile-schemas" --strict --targetdir="$share/glib-2.0/schemas" "$schemas"
cp "$brew/opt/adwaita-icon-theme/share/icons/Adwaita/index.theme" "$share/icons/Adwaita/"
cp -R "$brew/opt/adwaita-icon-theme/share/icons/Adwaita/symbolic" "$share/icons/Adwaita/"
# GTK draws its icons itself. An empty list keeps gdk-pixbuf from loading
# Homebrew's own loaders, and with them a second GLib.
mkdir -p "$contents/Resources/lib/gdk-pixbuf-2.0"
echo "# No loaders" > "$contents/Resources/lib/gdk-pixbuf-2.0/loaders.cache"
formulas+=(adwaita-icon-theme)

step "icon and Info.plist"
iconset="$(mktemp -d)/Backstage2D.iconset"
mkdir "$iconset"
for size in 16 32 128 256 512; do
    for scale in 1 2; do
        pixels=$((size * scale))
        name="icon_${size}x$size"
        [[ $scale == 1 ]] || name+="@2x"
        # Apple's grid: the shape is 824 of 1024 wide, with a clear margin.
        shape=$((pixels * 824 / 1024 / 2 * 2))
        margin=$(((pixels - shape) / 2))
        "$brew/opt/librsvg/bin/rsvg-convert" -w $shape -h $shape --page-width $pixels --page-height $pixels \
            --left $margin --top $margin assets/icon/backstage2d.svg -o "$iconset/$name.png"
    done
done
iconutil -c icns "$iconset" -o "$contents/Resources/Backstage2D.icns"
# The newest macOS that any of the files needs.
minimum=$(for file in "$contents"/MacOS/* "$contents"/Frameworks/*; do
    otool -l "$file" | awk '$1 == "minos" { print $2 }'
done | sort -t. -k1,1n -k2,2n | tail -1)
cat > "$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>org.backstage2d.Backstage2D</string>
    <key>CFBundleName</key><string>Backstage2D</string>
    <key>CFBundleDisplayName</key><string>Backstage2D</string>
    <key>CFBundleExecutable</key><string>backstage_tools</string>
    <key>CFBundleIconFile</key><string>Backstage2D</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>$minimum</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$contents/Info.plist"

step "licence notices"
licenses="$contents/Resources/licenses"
mkdir -p "$licenses"
cp LICENSE LICENSE-GPL-3.0 LICENSE-MIT LICENSE-APACHE "$licenses/"
cp assets/fonts/atkinson-hyperlegible-next/OFL.txt "$licenses/Atkinson-Hyperlegible-Next-OFL.txt"
scripts/notices.py "$target" > "$licenses/rust-crates.txt"
{
    echo "Backstage2D $version. Its source: https://github.com/unFocus/Backstage2D/tree/$BACKSTAGE_ENGINE_REV"
    echo
    echo "The libraries below are Homebrew's builds, with only the paths to each other changed."
    echo "The source of the exact version of each (its .rb file here is Homebrew's recipe, with any patches):"
    echo
} > "$licenses/README.txt"
unlicensed=()
while read -r formula; do
    folder=$(realpath "$brew/opt/$formula")
    # Homebrew keeps the recipe that it built each library with.
    recipe="$folder/.brew/$formula.rb"
    url=$(sed -n 's/^ *url "\([^"]*\)".*/\1/p' "$recipe" | head -1)
    [[ -n "$url" ]] || fail "no source address in $recipe"
    echo "$formula $(basename "$folder"): $url" >> "$licenses/README.txt"
    cp "$recipe" "$licenses/$formula.rb"
    found=
    while read -r file; do
        cp "$file" "$licenses/$formula-$(basename "$file")"
        found=yes
    done < <(find -L "$folder" -maxdepth 2 -type f \( -ipath "$folder/licenses/*" -o -ipath "$folder/copying*" \
        -o -ipath "$folder/licen[sc]e*" -o -ipath "$folder/copyright*" -o -ipath "$folder/notice*" \
        -o -ipath "$folder/*gpl*" \))
    [[ -n "$found" ]] || unlicensed+=("$formula")
done < <(printf '%s\n' "${formulas[@]}" | sort -u)
[[ ${#unlicensed[@]} -eq 0 ]] || fail "no licence text found for: ${unlicensed[*]}"

step "signing (ad hoc) and checking"
for file in "$contents"/Frameworks/* "$contents"/MacOS/backstage_{stage,player}; do
    codesign --force --sign - "$file"
done
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
if stray=$(for file in "$contents"/MacOS/* "$contents"/Frameworks/*; do needs "$file"; done |
    grep -v '^@executable_path/../Frameworks/'); then
    fail "libraries outside the app: $stray"
fi

zip="$out/Backstage2D-$version-macos-arm64.zip"
ditto -c -k --keepParent "$app" "$zip"
step "ready, for macOS $minimum or later ($(du -h "$zip" | cut -f1 | tr -d ' '))"
echo "$zip"
