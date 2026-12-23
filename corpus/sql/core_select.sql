-- Core SELECT, expressions, CTEs, joins, window functions (Milestones 2-3)
SELECT 1 AS one, 'hello' AS greeting, true, NULL, $1;
SELECT id, name, meta->>'role' AS role
FROM users
WHERE active AND created_at >= now() - INTERVAL '7 days'
ORDER BY id DESC NULLS LAST
LIMIT 25 OFFSET 10;

WITH RECURSIVE tree AS (
    SELECT id, parent_id, 0 AS depth FROM nodes WHERE parent_id IS NULL
    UNION ALL
    SELECT n.id, n.parent_id, t.depth + 1
    FROM nodes n
    JOIN tree t ON n.parent_id = t.id
)
SELECT id, depth, row_number() OVER (PARTITION BY depth ORDER BY id) AS rn
FROM tree;
