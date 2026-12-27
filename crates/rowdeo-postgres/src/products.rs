//! The databases that speak the PostgreSQL protocol, and all that sets them apart. The rest of the
//! driver never asks which one it talks to.

use rowdeo_core::{Address, Capabilities, Place, Product};

use crate::{
    explore::{self, Column},
    questdb,
};

const PORT: u16 = 5432;

const fn server(port: u16, tls: bool) -> Address {
    Address::Server {
        port,
        tls_port: if tls { Some(port) } else { None },
        user: true,
    }
}

pub const PRODUCTS: &[Product] = &[
    Product {
        id: "postgres",
        name: "PostgreSQL",
        address: server(PORT, true),
        read_only: true,
        hint: None,
        capabilities: Capabilities {
            foreign_keys: true,
            explain: true,
            locks: true,
            replication: true,
            explore: true,
            import: true,
            new_table: Some(Place::Schema),
        },
    },
    Product {
        id: "timescaledb",
        name: "TimescaleDB",
        address: server(PORT, true),
        read_only: true,
        hint: None,
        capabilities: Capabilities {
            foreign_keys: true,
            explain: true,
            locks: true,
            replication: true,
            explore: true,
            import: true,
            new_table: Some(Place::Schema),
        },
    },
    Product {
        id: "cockroachdb",
        name: "CockroachDB",
        address: server(26257, true),
        read_only: true,
        hint: None,
        capabilities: Capabilities {
            foreign_keys: true,
            explain: true,
            // `pg_locks` is there, and always empty.
            locks: false,
            replication: false,
            explore: true,
            import: true,
            new_table: Some(Place::Schema),
        },
    },
    Product {
        id: "yugabytedb",
        name: "YugabyteDB",
        address: server(5433, true),
        read_only: true,
        hint: None,
        capabilities: Capabilities {
            foreign_keys: true,
            explain: true,
            locks: true,
            replication: true,
            explore: true,
            import: true,
            new_table: Some(Place::Schema),
        },
    },
    Product {
        id: "greenplum",
        name: "Greenplum",
        address: server(PORT, true),
        read_only: true,
        hint: None,
        capabilities: Capabilities {
            // Accepted, and never enforced.
            foreign_keys: false,
            explain: true,
            locks: true,
            replication: true,
            explore: true,
            import: true,
            new_table: Some(Place::Schema),
        },
    },
    Product {
        id: "risingwave",
        name: "RisingWave",
        address: server(4566, true),
        // `ALTER SYSTEM` and `RECOVER` go through a read-only transaction.
        read_only: false,
        hint: None,
        capabilities: Capabilities {
            foreign_keys: false,
            explain: true,
            locks: false,
            replication: false,
            explore: true,
            import: false,
            new_table: None,
        },
    },
    Product {
        id: "questdb",
        name: "QuestDB",
        address: server(8812, true),
        // `BEGIN READ ONLY` is accepted, and ignored.
        read_only: false,
        hint: Some(
            "Use the port of the PostgreSQL protocol, not the web console's. Only QuestDB Enterprise can encrypt it.",
        ),
        capabilities: Capabilities {
            foreign_keys: false,
            explain: true,
            locks: false,
            replication: false,
            explore: true,
            import: false,
            new_table: None,
        },
    },
    Product {
        id: "h2",
        name: "H2",
        // Its PostgreSQL server has no TLS.
        address: server(5435, false),
        read_only: false,
        hint: Some("H2 must be running its PostgreSQL server (the -pg option)."),
        capabilities: Capabilities {
            foreign_keys: true,
            explain: true,
            locks: true,
            replication: false,
            explore: true,
            import: false,
            new_table: None,
        },
    },
];

#[derive(Clone, Copy)]
pub struct Flavor {
    /// Reads the version, shown after the name of the product.
    pub version: &'static str,
    /// Opens the transaction of a statement on a read-only connection. No statement run in it may
    /// make it read-write again: `connect` checks that.
    pub begin_read_only: &'static str,
    /// Queries of the tree. See `introspect::nodes` for what they return.
    pub databases: &'static str,
    pub schemas: &'static str,
    pub relations: &'static str,
    pub columns: &'static str,
    /// Reads the names of the columns the server keeps to itself: absent from `SELECT *`, though
    /// the catalog has them.
    pub hidden: Option<&'static str>,
    /// Reads the names of the columns that sort a table without a key, hidden ones included.
    pub order: Option<&'static str>,
    /// Makes the order of the storage hold, for a table that nothing else can sort.
    pub storage_order: Option<&'static str>,
    /// Ignores the cancel request of the protocol: takes `KILL`, and the id of `SHOW PROCESSLIST`.
    pub kill: bool,
    /// The table tab can write: that takes real transactions, row locks and enforced keys.
    pub edits: bool,
    /// A new table is there at once, whatever becomes of the transaction.
    pub commits_tables: bool,
    /// Knows `LIMIT 100 OFFSET 200`, rather than `LIMIT 200,300`.
    pub offset: bool,
    /// Reads whether a table can be sampled, and about how many rows and bytes it has. Without it,
    /// Explore counts the rows as far as it would read them, and never samples.
    pub size: Option<&'static str>,
    /// Explore reads all the rows of a table that has no more than this.
    pub whole_rows: i64,
    /// Reads the name of each column, that of its type (the one it is made of, for a domain) and its
    /// category. It is given the name of the table, as a literal. Without it, the type that `columns` shows is all there is to know.
    pub types: Option<fn(&str) -> String>,
    /// The decimal type to compute with.
    pub exact: &'static str,
    /// The highest number it can take, if there are values above it.
    pub highest: Option<&'static str>,
    /// SQL that writes the result of another, a text, as a literal.
    pub literal: fn(&str) -> String,
    /// Writes the SQL that measures a column.
    pub statement: fn(&Flavor, &Column, &str, &str) -> String,
    /// Has `corr`.
    pub correlates: bool,
    /// Reads the names of the columns whose order costs nothing, for Explore to read the first
    /// rows of a table. Without it, they are those of the storage.
    pub first: Option<&'static str>,
}

macro_rules! databases {
    ($system:literal, $bytes:literal) => {
        concat!(
            "SELECT datname::text, NULL::text, '', NULL::int8, ",
            $bytes,
            " FROM pg_catalog.pg_database
            WHERE datallowconn AND NOT datistemplate AND has_database_privilege(oid, 'CONNECT')
                AND datname NOT IN (",
            $system,
            ") ORDER BY datname"
        )
    };
}

/// System schemas are left out.
macro_rules! schemas {
    ($system:literal) => {
        concat!(
            "SELECT nspname::text, NULL::text, ''
            FROM pg_catalog.pg_namespace
            WHERE nspname !~ '^(pg_|information_schema$",
            $system,
            ")' ORDER BY nspname"
        )
    };
}

/// Partitions are left out: their parent table shows their rows. The number of rows is the
/// server's estimate.
macro_rules! relations {
    ($rows:literal, $bytes:literal) => {
        concat!(
            "SELECT c.relname::text, NULL::text, c.relkind::text, ",
            $rows,
            ", ",
            $bytes,
            " FROM pg_catalog.pg_class c
            JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
            WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'f', 'v', 'm')
                AND c.relispartition IS NOT TRUE
            ORDER BY c.relname"
        )
    };
}

/// As the planner does: the rows per page of the last ANALYZE, times the pages of today. Before the
/// first ANALYZE, rows of 100 bytes. Partitions count for their parent.
macro_rules! size {
    ($sampled:literal) => {
        concat!(
            "WITH RECURSIVE parts AS (
                SELECT c.oid FROM pg_catalog.pg_class c
                JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
                WHERE n.nspname = $1 AND c.relname = $2
                UNION
                SELECT i.inhrelid FROM pg_catalog.pg_inherits i JOIN parts ON i.inhparent = parts.oid
            )
            SELECT bool_and(c.relkind IN ('r', 'p', 'm')) AND ",
            $sampled,
            ", sum(CASE WHEN c.relpages > 0 AND c.reltuples > 0
                    THEN c.reltuples / c.relpages * size / current_setting('block_size')::int
                    ELSE size / 100 END)::int8,
                sum(size)::int8
            FROM parts JOIN pg_catalog.pg_class c ON c.oid = parts.oid
            CROSS JOIN LATERAL (
                SELECT CASE WHEN c.relkind IN ('r', 'm')
                    THEN COALESCE(pg_catalog.pg_relation_size(c.oid), 0) ELSE 0 END AS size
            ) s"
        )
    };
}

/// Names of the columns of the primary key, in order.
pub const PRIMARY_KEY: &str = "SELECT a.attname::text
    FROM pg_catalog.pg_index i
    JOIN pg_catalog.pg_class c ON c.oid = i.indrelid
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    CROSS JOIN unnest(i.indkey::int2[]) WITH ORDINALITY k (attnum, position)
    JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum = k.attnum
    WHERE i.indisprimary AND n.nspname = $1 AND c.relname = $2
    ORDER BY k.position";

const POSTGRES: Flavor = Flavor {
    version: "SELECT current_setting('server_version')",
    // `default_transaction_read_only` alone can be turned off by a simple SET. A read-only
    // transaction cannot be made read-write once it has read something.
    begin_read_only: "BEGIN READ ONLY; SELECT 1",
    databases: databases!("''", "pg_catalog.pg_database_size(oid)"),
    schemas: schemas!(""),
    // -1 row until the first ANALYZE. A table with children (inheritance, hypertable) only counts
    // its own rows and bytes, which is not what it shows: better to say nothing.
    relations: relations!(
        "CASE WHEN c.relkind IN ('p', 'm') OR c.relkind = 'r' AND NOT c.relhassubclass
            THEN c.reltuples::int8 END",
        "CASE WHEN c.relkind = 'm' OR c.relkind = 'r' AND NOT c.relhassubclass
            THEN pg_catalog.pg_total_relation_size(c.oid) END"
    ),
    // The interface looks for the values of an enum in `enum('a', 'b')`.
    columns: "SELECT a.attname::text,
            pg_catalog.format_type(a.atttypid, a.atttypmod)
                || COALESCE((SELECT ' enum(' || string_agg(
                        '''' || replace(e.enumlabel::text, '''', '''''') || '''', ', '
                        ORDER BY e.enumsortorder) || ')'
                    FROM pg_catalog.pg_enum e WHERE e.enumtypid = a.atttypid), '')
                || CASE WHEN a.attnotnull THEN ' not null' ELSE '' END,
            ''
        FROM pg_catalog.pg_attribute a
        JOIN pg_catalog.pg_class c ON c.oid = a.attrelid
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped
        ORDER BY a.attnum",
    hidden: None,
    order: None,
    // By default, a scan may start in the middle of the table, or be shared between processes.
    storage_order: Some("SET synchronize_seqscans = off; SET max_parallel_workers_per_gather = 0"),
    kill: false,
    edits: true,
    commits_tables: false,
    offset: true,
    size: Some(size!("true")),
    whole_rows: 1_000_000,
    exact: "numeric",
    highest: None,
    literal: |sql| format!("quote_literal({sql})"),
    statement: explore::statement,
    correlates: true,
    types: Some(|_| {
        "SELECT a.attname::text, COALESCE(b.typname, t.typname)::text, t.typcategory::text
        FROM pg_catalog.pg_attribute a
        JOIN pg_catalog.pg_class c ON c.oid = a.attrelid
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        JOIN pg_catalog.pg_type t ON t.oid = a.atttypid
        LEFT JOIN pg_catalog.pg_type b ON b.oid = t.typbasetype
        WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped"
            .into()
    }),
    first: None,
};

const TIMESCALEDB: Flavor = Flavor {
    version: "SELECT coalesce(
            (SELECT extversion || ', ' FROM pg_catalog.pg_extension WHERE extname = 'timescaledb'),
            'extension not installed, '
        ) || 'PostgreSQL ' || current_setting('server_version')",
    // Those of the extension, with the chunks of the hypertables.
    schemas: schemas!("|_?timescaledb_"),
    // A compressed chunk says that it is empty, and TABLESAMPLE returns all of its rows. The views
    // of the extension are only there when it is, hence a query inside of the query.
    size: Some(size!(
        "CASE WHEN to_regclass('timescaledb_information.chunks') IS NULL THEN true
            ELSE pg_catalog.query_to_xml(format(
                'SELECT 1 FROM timescaledb_information.chunks
                WHERE is_compressed AND hypertable_schema = %L AND hypertable_name = %L LIMIT 1',
                $1::text, $2::text), true, false, '')::text NOT LIKE '%<row%' END"
    )),
    ..POSTGRES
};

const COCKROACHDB: Flavor = Flavor {
    version: "SELECT split_part(version(), ' ', 3)",
    // A read-only transaction can be made read-write at any time here, except when it reads the
    // past. By default, DDL would also commit it first, then run on its own.
    begin_read_only: "SET autocommit_before_ddl = off;
        BEGIN READ ONLY, AS OF SYSTEM TIME '-1us'; SELECT 1",
    commits_tables: true,
    databases: databases!("'system'", "NULL::int8"),
    schemas: schemas!("|crdb_internal$"),
    relations: relations!("NULL::int8", "NULL::int8"),
    // `rowid`, the key of the tables that have none, and the shards of an index.
    hidden: Some(
        "SELECT column_name::text FROM information_schema.columns
        WHERE table_schema = $1 AND table_name = $2 AND is_hidden = 'YES'",
    ),
    order: Some(PRIMARY_KEY),
    storage_order: None,
    size: None,
    whole_rows: 200_000,
    first: Some(PRIMARY_KEY),
    ..POSTGRES
};

const YUGABYTEDB: Flavor = Flavor {
    commits_tables: true,
    // 0 bytes until the first flush to disk, whatever the table holds.
    databases: databases!("'system_platform'", "NULL::int8"),
    relations: relations!(
        "CASE WHEN c.relkind IN ('r', 'p', 'm') THEN c.reltuples::int8 END",
        "CASE WHEN c.relkind IN ('r', 'm')
            THEN nullif(pg_catalog.pg_total_relation_size(c.oid), 0) END"
    ),
    // No TABLESAMPLE, and a key is sorted by its hash: the first rows are any rows.
    size: None,
    whole_rows: 200_000,
    ..POSTGRES
};

const GREENPLUM: Flavor = Flavor {
    version: "SELECT substring(version() FROM 'Greenplum Database ([^ ]+)')",
    schemas: schemas!("|gp_toolkit$"),
    // 0 row until the first ANALYZE.
    relations: relations!(
        "CASE WHEN c.relkind IN ('r', 'p', 'm') THEN nullif(c.reltuples::int8, 0) END",
        "CASE WHEN c.relkind IN ('r', 'm') THEN pg_catalog.pg_total_relation_size(c.oid) END"
    ),
    // The segments answer all at once, in no order. A replicated table is read from a single one.
    order: Some(
        "SELECT unnest(ARRAY['tableoid', 'gp_segment_id', 'ctid'])
        FROM pg_catalog.gp_distribution_policy d
        JOIN pg_catalog.pg_class c ON c.oid = d.localoid
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('r', 'p', 'm')
            AND d.policytype <> 'r'",
    ),
    ..POSTGRES
};

/// The key of a table or of a materialized view, hidden or not.
const ROW_ID: &str = "SELECT a.name FROM rw_catalog.rw_columns a
        JOIN pg_catalog.pg_class c ON c.oid = a.relation_id
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = $1 AND c.relname = $2 AND a.is_primary_key
        ORDER BY a.position";

/// A row inserted with a known key silently replaces the other one, and there are no read-write
/// transactions: writing is left to the user's own SQL.
const RISINGWAVE: Flavor = Flavor {
    version: "SELECT split_part(split_part(version(), 'RisingWave-', 2), ' ', 1)",
    databases: databases!("''", "NULL::int8"),
    schemas: schemas!("|rw_catalog$"),
    relations: relations!("NULL::int8", "NULL::int8"),
    order: Some(ROW_ID),
    storage_order: None,
    kill: true,
    edits: false,
    size: None,
    whole_rows: 200_000,
    first: Some(ROW_ID),
    // Its `numeric` has 28 digits: enough for any bigint, and for the sum of many.
    highest: Some("1e19"),
    correlates: false,
    types: None,
    ..POSTGRES
};

/// Tables have no key, and rows cannot be deleted.
const QUESTDB: Flavor = Flavor {
    version: "SELECT regexp_replace(build(), '^.*QuestDB ([^,]+),.*$', '$1')",
    databases: "SELECT current_database(), NULL::text, ''",
    schemas: "SELECT 'public', NULL::text, ''",
    relations: "SELECT table_name, NULL::text,
            CASE table_type WHEN 'V' THEN 'v' WHEN 'M' THEN 'm' ELSE 'r' END, table_row_count
        FROM tables() WHERE $1 = 'public' ORDER BY table_name",
    columns: "SELECT column_name, data_type, '' FROM information_schema.columns
        WHERE table_schema = $1 AND table_name = $2 ORDER BY ordinal_position",
    // A scan follows the storage.
    storage_order: None,
    edits: false,
    offset: false,
    size: None,
    whole_rows: 200_000,
    // The catalog only has the types of PostgreSQL that look like its own.
    types: Some(|table| {
        format!(
            "SELECT \"column\", lower(type), NULL::text FROM table_columns({table})
            WHERE $1 = 'public' AND $2 <> ''"
        )
    }),
    statement: |_, column, from, narrow| questdb::statement(column, from, narrow),
    ..POSTGRES
};

/// The checks that `edit` makes before it writes are not in its SQL.
const H2: Flavor = Flavor {
    version: "SELECT h2version()",
    databases: "SELECT current_database(), NULL::text, ''",
    schemas: "SELECT nspname, NULL::text, '' FROM pg_catalog.pg_namespace
        WHERE nspname NOT IN ('information_schema', 'pg_catalog') ORDER BY nspname",
    relations: "SELECT c.relname, NULL::text, c.relkind
        FROM pg_catalog.pg_class c
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = $1 AND c.relkind IN ('r', 'v')
        ORDER BY c.relname",
    columns: "SELECT a.attname,
            lower(format_type(a.atttypid, a.atttypmod))
                || CASE WHEN a.attnotnull THEN ' not null' ELSE '' END,
            ''
        FROM pg_catalog.pg_attribute a
        JOIN pg_catalog.pg_class c ON c.oid = a.attrelid
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0
        ORDER BY a.attnum",
    // A scan follows the storage.
    storage_order: None,
    edits: false,
    size: None,
    whole_rows: 200_000,
    // Its `numeric` divides with thousands of digits.
    exact: "decfloat(40)",
    // A backslash is an ordinary character there.
    literal: |sql| format!("'''' || replace({sql}, '''', '''''') || ''''"),
    types: None,
    ..POSTGRES
};

pub fn flavor(product: &Product) -> Flavor {
    match product.id {
        "timescaledb" => TIMESCALEDB,
        "cockroachdb" => COCKROACHDB,
        "yugabytedb" => YUGABYTEDB,
        "greenplum" => GREENPLUM,
        "risingwave" => RISINGWAVE,
        "questdb" => QUESTDB,
        "h2" => H2,
        _ => POSTGRES,
    }
}
