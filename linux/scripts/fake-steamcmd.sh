#!/bin/sh
# Stands in for SteamCMD in tests; it never talks to Steam. Point FRAME_RUST_STEAMCMD at it.
# What a download does follows FAKE_STEAMCMD_MODE, or else the item id.
# Signing in succeeds for every account name except `wrong`.
dir='' account='' id=''
while [ $# -gt 0 ]; do
    case $1 in
        +force_install_dir) dir=$2; shift 2 ;;
        +login) account=$2; shift 2 ;;
        +workshop_download_item) id=$3; shift 3 ;;
        *) shift ;;
    esac
done
echo "Logging in user '$account' to Steam Public..."
if [ -z "$id" ]; then
    [ "$account" != wrong ] || { echo "FAILED (Invalid Password)"; exit 5; }
    echo "OK"
    exit 0
fi

finish() {
    item=$dir/steamapps/workshop/content/431960/$id
    mkdir -p "$item"
    printf '{"title":"Fake item %s","type":"video","file":"a.mp4"}' "$id" >"$item/project.json"
    echo "Success. Downloaded item $id to \"$item\" (1 bytes) "
}

mode=${FAKE_STEAMCMD_MODE:-}
if [ -z "$mode" ]; then
    case $id in
        1) mode=ok ;; 2) mode=signed-out ;; 3) mode=fail ;; 4) mode=hang ;;
        6) mode=empty ;; 7) mode=flaky ;; 8) mode=links ;; *) mode=strange ;;
    esac
fi
mkdir -p "$dir/steamapps/workshop/downloads/431960/$id"
case $mode in
    ok) finish ;;
    slow) sleep "${FAKE_STEAMCMD_SECONDS:-8}"; finish ;;
    links) finish; ln -s /etc "$item/outside" ;;
    flaky)
        if [ -e "$dir/tried" ]; then finish; else
            : >"$dir/tried"
            echo "ERROR! Timeout downloading item $id"
        fi ;;
    signed-out) echo "Cached credentials not found."; exit 5 ;;
    fail) echo "ERROR! Download item $id failed (File Not Found)."; exit 8 ;;
    empty) echo "Success. Downloaded item $id to \"nowhere\" (0 bytes) " ;;
    hang)
        # Like steamcmd.sh, wait for a child that does the work.
        sleep 60 &
        echo $! >"$dir/../$id.pid"
        echo $$ >"$dir/../$id.group"
        wait ;;
    strange) printf '\033[1m\377\376 ??? Success.\r\nSuccess. Downloaded item 999 \n'; exit 42 ;;
esac
