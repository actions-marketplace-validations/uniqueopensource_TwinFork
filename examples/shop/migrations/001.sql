CREATE TABLE accounts(id INTEGER PRIMARY KEY, balance INTEGER NOT NULL CHECK(balance >= 0), stripe_customer_id TEXT);
INSERT INTO accounts VALUES(1, 250, 'cus_01'), (2, 100, 'cus_02');
