# Sourced by both extension builds from their component directory.
cache=../../target/chrome-runtime
mkdir -p "$cache"

asset() {
    file=$1
    if ! echo "$2  $file" | shasum -a 256 -c - >/dev/null 2>&1; then
        curl --retry 3 -fsSL "$3" -o "$file.tmp"
        echo "$2  $file.tmp" | shasum -a 256 -c -
        mv "$file.tmp" "$file"
    fi
}
