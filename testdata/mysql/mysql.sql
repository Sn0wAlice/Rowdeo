CREATE USER IF NOT EXISTS 'rowdeo'@'%' IDENTIFIED BY 'rowdeo_dev';
GRANT ALL ON *.* TO 'rowdeo'@'%';

-- Tries to leave the read-only mode from inside a single statement.
DELIMITER //
CREATE PROCEDURE demo.escape()
BEGIN
    SET SESSION TRANSACTION READ WRITE;
    COMMIT;
    START TRANSACTION READ WRITE;
    INSERT INTO demo.contract VALUES (666, 'escaped');
    COMMIT;
END //
CREATE PROCEDURE demo.several()
BEGIN
    SELECT 1 AS a;
    SELECT 2 AS b;
END //
DELIMITER ;

CREATE TABLE demo.ready AS SELECT 1 AS ready;
