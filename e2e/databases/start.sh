#!/bin/bash
# Port 2401: SSH for `tester`. Each database has a user `app` with a password of its own, and a
# table or collection that proves where one has landed. root opens MySQL, postgres opens PostgreSQL.
set -e
ssh-keygen -A >/dev/null
install -d -m 700 -o tester -g tester /home/tester/.ssh
install -m 600 -o tester -g tester /keys/authorized_keys /home/tester/.ssh/authorized_keys

mkdir -p /var/run/mysqld && chown mysql /var/run/mysqld && chmod 755 /var/run/mysqld
mysqld --user=mysql --performance-schema=OFF --innodb-buffer-pool-size=32M > /var/log/mysqld-test.log 2>&1 &
service postgresql start > /dev/null
redis-server --port 6379 --requirepass 'red is secret' --save '' --daemonize yes > /dev/null
mkdir -p /data/test && mongod --dbpath /data/test --wiredTigerCacheSizeGB 0.25 --fork --logpath /var/log/mongod-test.log > /dev/null
until mysqladmin ping --silent 2>/dev/null; do sleep 0.3; done
mysql -e "CREATE DATABASE shop; CREATE USER app@'%' IDENTIFIED BY 'my secret'; GRANT ALL ON shop.* TO app@'%'; CREATE TABLE shop.mysql_things (id INT)"
cd / && sudo -u postgres psql -q -c "CREATE USER app PASSWORD 'pg secret'" -c "CREATE DATABASE shop OWNER app"
sudo -u postgres psql -q -d shop -c "CREATE TABLE postgres_things (id INT)" -c "ALTER TABLE postgres_things OWNER TO app"
mongosh --quiet shop --eval "db.mongo_things.insertOne({a: 1}); db.getSiblingDB('admin').createUser({user: 'app', pwd: 'mongo secret', roles: ['root']})" > /dev/null
mongod --dbpath /data/test --shutdown > /dev/null
mongod --dbpath /data/test --wiredTigerCacheSizeGB 0.25 --auth --fork --logpath /var/log/mongod-test.log > /dev/null
exec /usr/sbin/sshd -D -e -f /dev/null -o Port=2401 -o UsePAM=yes -o PidFile=none -o PrintMotd=no -o MaxStartups=200 -o Subsystem="sftp internal-sftp"
