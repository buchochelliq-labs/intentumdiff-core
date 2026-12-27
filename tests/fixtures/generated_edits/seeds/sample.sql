-- Orders and the customers who placed them.
CREATE TABLE customers (
    id INT PRIMARY KEY,
    name VARCHAR(40) NOT NULL,
    active BOOLEAN DEFAULT TRUE
);

CREATE TABLE orders (
    id INT PRIMARY KEY,
    customer_id INT NOT NULL,
    status VARCHAR(10) DEFAULT 'open',
    amount INT
);

INSERT INTO customers (id, name, active) VALUES (1, 'Ada', TRUE), (2, 'Alan', FALSE);

SELECT c.name, COUNT(*) AS n, MAX(o.amount) AS top
FROM customers c
LEFT JOIN orders o ON o.customer_id = c.id
WHERE o.status = 'open' AND o.amount > 10
GROUP BY c.name
HAVING COUNT(*) >= 2
ORDER BY n DESC, c.name ASC
LIMIT 5;

SELECT id FROM orders WHERE amount BETWEEN 1 AND 9
UNION ALL
SELECT id FROM customers WHERE name IS NOT NULL OR active = TRUE;

SELECT DISTINCT status, CASE WHEN amount < 5 THEN 'small' ELSE 'large' END AS size
FROM orders
WHERE customer_id IN (SELECT id FROM customers WHERE active = FALSE);

UPDATE orders SET status = 'closed', amount = amount + 1 WHERE id = 7;

DELETE FROM orders WHERE status <> 'open' AND amount <= 3;
