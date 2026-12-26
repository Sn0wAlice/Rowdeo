# Runs init.sql on the libSQL server, unless it was done. The image has no HTTP client.
set -eu

run() { # Prints the answer.
    local sql=$1 body
    sql=${sql//\\/\\\\}
    sql=${sql//\"/\\\"}
    sql=${sql//$'\n'/\\n}
    body="{\"requests\":[{\"type\":\"sequence\",\"sql\":\"$sql\"},{\"type\":\"close\"}]}"
    exec 3<>/dev/tcp/127.0.0.1/8080
    printf 'POST /v3/pipeline HTTP/1.0\r\nAuthorization: Basic %s\r\nContent-Length: %s\r\n\r\n%s' \
        "${SQLD_HTTP_AUTH#basic:}" "$(printf %s "$body" | wc -c)" "$body" >&3
    cat <&3
}

succeeds() {
    [[ $(run "$1") == *'"results":[{"type":"ok"'* ]]
}

succeeds "SELECT 1 FROM contract" || succeeds "BEGIN; $(cat /init.sql) COMMIT;"
