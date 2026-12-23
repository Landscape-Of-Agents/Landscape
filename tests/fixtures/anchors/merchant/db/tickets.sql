-- name: overdue_tickets
SELECT t.id, t.created_at FROM tickets t JOIN escalation_policy p ON p.region = t.region WHERE t.created_at < $1 AND t.status <> 'closed';

-- name: mark_escalated
UPDATE tickets SET status = 'escalated' WHERE id = $1;
