#!/system/bin/sh

TARGET_PORT="5555"

# Wait for Android's boot sequence before restarting adbd.
until [ "$(getprop sys.boot_completed)" = "1" ]; do
    sleep 2
done
sleep 10

while :; do
    current_port="$(getprop service.adb.tcp.port 2>/dev/null)"
    adbd_state="$(getprop init.svc.adbd 2>/dev/null)"
    if [ "$current_port" != "$TARGET_PORT" ] || [ "$adbd_state" != "running" ]; then
        setprop service.adb.tcp.port "$TARGET_PORT"
        stop adbd
        start adbd
    fi
    sleep 10
done
