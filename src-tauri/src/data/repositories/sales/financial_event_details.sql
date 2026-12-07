-- Detailed, independently typed rows for an event-date report.  Keeping each
-- document, line, tender and allocation in its own row prevents join fan-out.
WITH
sales_in_period AS (
    SELECT s.id, s.reference, s.occurred_at, s.total_minor, s.cost_total_minor
      FROM sales s
     WHERE s.kind = 'sale' AND s.occurred_at >= ?1 AND s.occurred_at < ?2
),
cancellations_in_period AS (
    SELECT r.original_sale_id, r.reversal_sale_id, r.occurred_at,
           original.reference AS original_reference,
           reversal.reference AS event_reference,
           reversal.total_minor, reversal.cost_total_minor
      FROM sale_reversals r
      LEFT JOIN sales original ON original.id = r.original_sale_id
      LEFT JOIN sales reversal ON reversal.id = r.reversal_sale_id
     WHERE r.occurred_at >= ?1 AND r.occurred_at < ?2
),
returns_in_period AS (
    SELECT sr.id, sr.original_sale_id, sr.return_sale_id, sr.exchange_sale_id,
           sr.occurred_at, sr.refund_minor, sr.cost_returned_minor,
           sr.damaged_cost_minor, original.reference AS original_reference,
           returned.reference AS event_reference
      FROM sale_returns sr
      LEFT JOIN sales original ON original.id = sr.original_sale_id
      LEFT JOIN sales returned ON returned.id = sr.return_sale_id
     WHERE sr.occurred_at >= ?1 AND sr.occurred_at < ?2
)
SELECT event_kind, detail_kind, occurred_at, event_reference, original_reference,
       product_name, quantity, amount_minor, cost_minor, damaged_cost_minor,
       return_condition, payment_method, payment_amount_minor, linked_product_name,
       product_kind
  FROM (
    SELECT 'sale' event_kind, 'document' detail_kind, s.occurred_at,
           s.reference event_reference, NULL original_reference,
           NULL product_name, NULL quantity, s.total_minor amount_minor,
           s.cost_total_minor cost_minor, NULL damaged_cost_minor,
           NULL return_condition, NULL payment_method, NULL payment_amount_minor,
           NULL linked_product_name, NULL product_kind
      FROM sales_in_period s
    UNION ALL
    SELECT 'sale', 'line', s.occurred_at, s.reference, NULL,
           l.product_name, l.quantity, l.line_total_minor,
           l.line_cost_minor,
           NULL, NULL, NULL, NULL, NULL,
           CASE WHEN d.kind IN ('phone', 'used') THEN 'phone'
                WHEN d.kind = 'item' THEN 'item' ELSE NULL END
      FROM sales_in_period s
      JOIN sale_lines l ON l.sale_id = s.id
      LEFT JOIN products p ON p.id = l.product_id
      LEFT JOIN departments d ON d.id = COALESCE(l.department_id, p.department_id)
    UNION ALL
    SELECT 'sale', 'payment', s.occurred_at, s.reference, NULL,
           NULL, NULL, NULL, NULL, NULL, NULL, p.method, p.amount_minor, NULL, NULL
      FROM sales_in_period s JOIN sale_payments p ON p.sale_id = s.id
    UNION ALL
    SELECT 'cancellation', 'document', c.occurred_at, c.event_reference,
           c.original_reference, NULL, NULL, c.total_minor, c.cost_total_minor,
           NULL, NULL, NULL, NULL, NULL, NULL
      FROM cancellations_in_period c
    UNION ALL
    SELECT 'cancellation', 'line', c.occurred_at, c.event_reference,
           c.original_reference, l.product_name, l.quantity, l.line_total_minor,
           l.line_cost_minor, NULL, NULL, NULL, NULL, original_line.product_name,
           CASE WHEN d.kind IN ('phone', 'used') THEN 'phone'
                WHEN d.kind = 'item' THEN 'item' ELSE NULL END
      FROM cancellations_in_period c
      JOIN sale_lines l ON l.sale_id = c.reversal_sale_id
      LEFT JOIN sale_lines original_line ON original_line.id = l.reverses_line_id
      LEFT JOIN products p ON p.id = COALESCE(l.product_id, original_line.product_id)
      LEFT JOIN departments d ON d.id = COALESCE(l.department_id, original_line.department_id, p.department_id)
    UNION ALL
    SELECT 'cancellation', 'payment', c.occurred_at, c.event_reference,
           c.original_reference, NULL, NULL, NULL, NULL, NULL, NULL,
           p.method, p.amount_minor, NULL, NULL
      FROM cancellations_in_period c JOIN sale_payments p ON p.sale_id = c.reversal_sale_id
    UNION ALL
    SELECT 'return', 'document', r.occurred_at, r.event_reference,
           r.original_reference, NULL, NULL, r.refund_minor,
           r.cost_returned_minor, r.damaged_cost_minor, NULL, NULL, NULL, NULL, NULL
      FROM returns_in_period r
    UNION ALL
    SELECT 'return', 'line', r.occurred_at, r.event_reference,
           r.original_reference, l.product_name, l.quantity, l.line_total_minor,
           CASE WHEN l.return_condition = 'intact' THEN l.line_cost_minor ELSE 0 END,
           NULL, l.return_condition, NULL, NULL,
           original_line.product_name,
           CASE WHEN d.kind IN ('phone', 'used') THEN 'phone'
                WHEN d.kind = 'item' THEN 'item' ELSE NULL END
      FROM returns_in_period r
      JOIN sale_lines l ON l.sale_id = r.return_sale_id
      LEFT JOIN sale_lines original_line ON original_line.id = l.reverses_line_id
      LEFT JOIN products p ON p.id = COALESCE(l.product_id, original_line.product_id)
      LEFT JOIN departments d ON d.id = COALESCE(l.department_id, original_line.department_id, p.department_id)
    UNION ALL
    SELECT 'return', 'payment', r.occurred_at, r.event_reference,
           r.original_reference, NULL, NULL, NULL, NULL, NULL, NULL,
           p.method, p.amount_minor, NULL, NULL
      FROM returns_in_period r JOIN sale_payments p ON p.sale_id = r.return_sale_id
    UNION ALL
    SELECT 'return', 'payment_allocation', r.occurred_at, r.event_reference,
           r.original_reference, NULL, NULL, a.amount_minor, NULL, NULL, NULL,
           original_payment.method, a.amount_minor, original_sale.reference, NULL
      FROM returns_in_period r
      JOIN sale_payments refund_payment ON refund_payment.sale_id = r.return_sale_id
      JOIN refund_allocation_effective a ON a.reversal_payment_id = refund_payment.id
      JOIN sale_payments original_payment ON original_payment.id = a.original_payment_id
      JOIN sales original_sale ON original_sale.id = original_payment.sale_id
  ) rows
 ORDER BY occurred_at, event_kind, event_reference, detail_kind, product_name;
