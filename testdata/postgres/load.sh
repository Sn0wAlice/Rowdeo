# Loads /init.sql once: `contract` is the last thing it creates. `$1` is psql, `$2` the server.
"$1" "$2" -qc "SELECT id FROM contract" >/dev/null 2>&1 ||
    "$1" "$2" -q -v ON_ERROR_STOP=1 -f /init.sql
