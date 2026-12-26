DROP DATABASE test;
CREATE USER 'rowdeo'@'%' IDENTIFIED BY 'rowdeo_dev';
GRANT ALL ON *.* TO 'rowdeo'@'%';
CREATE TABLE demo.ready (ready int);
