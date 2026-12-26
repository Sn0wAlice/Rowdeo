CREATE USER rowdeo WITH SUPERUSER PASSWORD 'rowdeo_dev';
SET RW_IMPLICIT_FLUSH = true;
-- Without a key: the server adds a hidden `_row_id`.
CREATE TABLE no_key (n int, label varchar);
INSERT INTO no_key SELECT i, i::varchar FROM generate_series(1, 1000) AS t (i);
CREATE MATERIALIZED VIEW by_length AS
SELECT length(label) AS digits, count(*) AS labels FROM no_key GROUP BY 1;

-- What rowdeo-testkit expects of every database.
CREATE TABLE contract (id bigint PRIMARY KEY, name varchar);
INSERT INTO contract VALUES
    (1, 'Ada'), (2, NULL), (9007199254740993, '<b>é🦀</b> ''q'' "d" \ ` ;--');
