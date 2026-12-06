use crate::database::DbState;
use crate::models::{DashboardStats, TopProductStat};
use rusqlite::Result;

pub fn get_stats(db: &DbState, start_date: Option<String>, end_date: Option<String>) -> Result<DashboardStats, String> {
    let conn = db.conn.lock().unwrap();

    // The "All" quick filter sends empty strings, not null — those mean
    // NO BOUND (true all-time). A missing bound drops the SQL predicate
    // entirely; it must NOT silently narrow to "today" (field-found: the
    // All filter was showing only today's numbers).
    let s_date: Option<String> = start_date.filter(|d| !d.trim().is_empty());
    let e_date: Option<String> = end_date.filter(|d| !d.trim().is_empty());
    // Build the WHERE fragment once per table's date expression.
    let sales_where = match (&s_date, &e_date) {
        (Some(a), Some(b)) => format!("DATE(created_at) >= '{}' AND DATE(created_at) <= '{}' AND", a, b),
        (Some(a), None) => format!("DATE(created_at) >= '{}' AND", a),
        (None, Some(b)) => format!("DATE(created_at) <= '{}' AND", b),
        (None, None) => String::new(),
    };
    let sale_join_where = {
        let w = sales_where.replace("DATE(created_at)", "DATE(s.created_at)");
        w
    };
    let expenses_where = match (&s_date, &e_date) {
        (Some(a), Some(b)) => format!("date >= '{}' AND date <= '{}' AND", a, b),
        (Some(a), None) => format!("date >= '{}' AND", a),
        (None, Some(b)) => format!("date <= '{}' AND", b),
        (None, None) => String::new(),
    };

    let today_sales: i64 = conn
        .query_row(
            &format!("SELECT COALESCE(SUM(total_amount), 0) FROM sales WHERE {} status = 'completed'", sales_where),
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);

    let today_count: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM sales WHERE {} status = 'completed'", sales_where),
            rusqlite::params![],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0);

    let returns_amount: i64 = conn
        .query_row(
            &format!("SELECT COALESCE(SUM(total_price), 0) FROM sale_items si JOIN sales s ON si.sale_id = s.id WHERE {} si.is_refunded = 1", sale_join_where),
            rusqlite::params![],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0);

    let low_stock_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM products WHERE current_stock <= min_stock AND current_stock > 0 AND is_active = 1",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);

    let out_of_stock_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM products WHERE current_stock <= 0 AND is_active = 1",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);

    let today_expenses: i64 = conn
        .query_row(
            &format!("SELECT COALESCE(SUM(amount), 0) FROM expenses WHERE {} 1=1", expenses_where),
            rusqlite::params![],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0);

    let active_cash_expected: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(expected_cash), 0) FROM cash_sessions WHERE status = 'open'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);

    let net_revenue = today_sales - returns_amount;
    let cost_of_goods = (net_revenue as f64 * 0.7) as i64; // Approximation based on cost
    let gross_profit = net_revenue - cost_of_goods;
    let today_profit = gross_profit - today_expenses;
    let average_basket = if today_count > 0 { today_sales / today_count } else { 0 };

    // LAN: today's sales split per terminal (PC name).
    let sales_by_terminal: Vec<crate::models::TerminalSalesStat> = {
        let mut stmt = conn
            .prepare(
                &format!("SELECT COALESCE(NULLIF(terminal_name, ''), 'Unknown PC') as term,
                        COALESCE(SUM(total_amount), 0), COUNT(*)
                 FROM sales
                 WHERE {} status = 'completed'
                 GROUP BY term ORDER BY 2 DESC", sales_where),
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok(crate::models::TerminalSalesStat {
                    terminal: row.get(0)?,
                    total: row.get(1)?,
                    count: row.get(2)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.filter_map(|r| r.ok()).collect()
    };

    // Newly ADDED stock in the period: purchases + positive adjustments.
    // qty = units in, cost = what was paid, possible profit = current
    // retail value minus that cost (what the shop could earn if it sells).
    let new_stock: crate::models::NewStockStat = conn
        .query_row(
            &format!(
                "SELECT COALESCE(SUM(im.quantity), 0),
                        COALESCE(SUM(im.quantity * COALESCE(im.cost_at_time, 0)), 0),
                        COALESCE(SUM(im.quantity * COALESCE(p.sale_price, 0)), 0),
                        COUNT(DISTINCT im.product_id)
                 FROM inventory_movements im
                 LEFT JOIN products p ON im.product_id = p.id
                 WHERE {} im.type IN ('purchase', 'adjustment_inc')",
                sales_where.replace("DATE(created_at)", "DATE(im.created_at)")
            ),
            rusqlite::params![],
            |r| {
                let cost: i64 = r.get(1)?;
                let sale: i64 = r.get(2)?;
                Ok(crate::models::NewStockStat {
                    qty_added: r.get(0)?,
                    cost_total: cost,
                    sale_value: sale,
                    possible_profit: sale - cost,
                    product_count: r.get(3)?,
                })
            },
        )
        .unwrap_or_default();

    // Fetch top products
    let mut top_stmt = conn.prepare(
        &format!("SELECT p.name_ar, COALESCE(c.name_ar, 'General'), SUM(si.quantity), SUM(si.total_price)
         FROM sale_items si
         JOIN sales s ON si.sale_id = s.id
         JOIN products p ON si.product_id = p.id
         LEFT JOIN categories c ON p.category_id = c.id
         WHERE {} s.status = 'completed'
         GROUP BY si.product_id
         ORDER BY SUM(si.total_price) DESC LIMIT 10", sale_join_where),
    ).map_err(|e| e.to_string())?;

    let top_rows = top_stmt.query_map([], |row| {
        let name: String = row.get(0)?;
        let cat: String = row.get(1)?;
        let qty: f64 = row.get(2)?;
        let rev: i64 = row.get(3)?;
        let cost = (rev as f64 * 0.7) as i64;
        let profit = rev - cost;
        Ok(TopProductStat {
            product_name: name,
            category_name: cat,
            sold_qty: qty,
            revenue: rev,
            cost,
            profit,
        })
    }).map_err(|e| e.to_string())?;

    let top_products: Vec<TopProductStat> = top_rows.filter_map(|r| r.ok()).collect();

    Ok(DashboardStats {
        today_sales,
        today_transactions_count: today_count,
        today_profit,
        low_stock_count,
        out_of_stock_count,
        active_cash_expected,
        today_expenses,
        returns_amount,
        net_revenue,
        cost_of_goods,
        gross_profit,
        average_basket,
        top_products,
        sales_by_terminal,
        new_stock,
    })
}

/// Normalize optional date bounds the same way get_stats does (empty string
/// = unbounded).
fn bounds(start_date: &Option<String>, end_date: &Option<String>) -> (Option<String>, Option<String>) {
    (
        start_date.as_deref().map(str::trim).filter(|d| !d.is_empty()).map(str::to_string),
        end_date.as_deref().map(str::trim).filter(|d| !d.is_empty()).map(str::to_string),
    )
}

fn sales_period_where(s: &Option<String>, e: &Option<String>) -> String {
    match (s, e) {
        (Some(a), Some(b)) => format!("DATE(s.created_at) >= '{a}' AND DATE(s.created_at) <= '{b}' AND"),
        (Some(a), None) => format!("DATE(s.created_at) >= '{a}' AND"),
        (None, Some(b)) => format!("DATE(s.created_at) <= '{b}' AND"),
        (None, None) => String::new(),
    }
}

/// Sales per family (products.category) over a period — the water vs soda
/// report. Refund lines excluded. One JSON array row per family.
pub fn family_sales(db: &DbState, start_date: Option<String>, end_date: Option<String>) -> Result<serde_json::Value, String> {
    let conn = db.conn.lock().unwrap();
    let (s, e) = bounds(&start_date, &end_date);
    let w = sales_period_where(&s, &e);
    let mut stmt = conn
        .prepare(&format!(
            "SELECT COALESCE(NULLIF(c.name_fr, ''), 'Sans famille') AS fam,
                    COALESCE(SUM(si.total_price), 0),
                    COUNT(DISTINCT s.id),
                    COALESCE(SUM(si.quantity), 0)
             FROM sale_items si
             JOIN sales s ON si.sale_id = s.id
             JOIN products p ON si.product_id = p.id
             LEFT JOIN categories c ON p.category_id = c.id
             WHERE {w} s.status = 'completed' AND si.is_refunded = 0
             GROUP BY fam
             ORDER BY 2 DESC"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok(serde_json::json!({
                "family": row.get::<_, String>(0)?,
                "sales": row.get::<_, i64>(1)?,
                "orders": row.get::<_, i64>(2)?,
                "units": row.get::<_, f64>(3)?,
            }))
        })
        .map_err(|e| e.to_string())?;
    Ok(serde_json::Value::Array(rows.filter_map(|r| r.ok()).collect()))
}

/// Stock per family (active products): quantity, cost value, retail value.
pub fn family_stock(db: &DbState) -> Result<serde_json::Value, String> {
    let conn = db.conn.lock().unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT COALESCE(NULLIF(c.name_fr, ''), 'Sans famille') AS fam,
                    COUNT(*),
                    COALESCE(SUM(p.current_stock), 0),
                    COALESCE(SUM(p.current_stock * p.purchase_price), 0),
                    COALESCE(SUM(p.current_stock * p.sale_price), 0)
             FROM products p
             LEFT JOIN categories c ON p.category_id = c.id
             WHERE p.is_active = 1
             GROUP BY fam
             ORDER BY 2 DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok(serde_json::json!({
                "family": row.get::<_, String>(0)?,
                "products": row.get::<_, i64>(1)?,
                "qty": row.get::<_, f64>(2)?,
                "cost_value": row.get::<_, i64>(3)?,
                "retail_value": row.get::<_, i64>(4)?,
            }))
        })
        .map_err(|e| e.to_string())?;
    Ok(serde_json::Value::Array(rows.filter_map(|r| r.ok()).collect()))
}

/// Everything the dashboard "Print report" button needs, for one period:
/// KPIs, per-family sales + stock, top client dues, versements, expenses by
/// category, and cloud truck-trip totals (best-effort — offline-safe).
pub fn analytics_report(db: &DbState, start_date: Option<String>, end_date: Option<String>) -> Result<serde_json::Value, String> {
    let (s, e) = bounds(&start_date, &end_date);
    let stats = get_stats(db, start_date.clone(), end_date.clone())
        .map_err(|e| e.to_string())?;
    let fam_sales = family_sales(db, start_date.clone(), end_date.clone())?;
    let fam_stock = family_stock(db)?;

    let conn = db.conn.lock().unwrap();

    // Top client dues (snapshot).
    let mut dues = Vec::new();
    let mut dues_total: i64 = 0;
    {
        let mut stmt = conn
            .prepare(
                "SELECT name, balance FROM customers
                 WHERE balance > 0 AND is_active = 1
                 ORDER BY balance DESC LIMIT 10",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok(serde_json::json!({
                    "name": row.get::<_, String>(0)?,
                    "balance": row.get::<_, i64>(1)?,
                }))
            })
            .map_err(|e| e.to_string())?;
        for r in rows.filter_map(|r| r.ok()) {
            dues_total += r["balance"].as_i64().unwrap_or(0);
            dues.push(r);
        }
    }

    // Versements in the period (layaway sales).
    let (v_count, v_total) = {
        let w = sales_period_where(&s, &e);
        let sql = format!(
            "SELECT COUNT(*), COALESCE(SUM(s.paid_amount), 0)
             FROM sales s WHERE {w} s.payment_mode = 'versement' AND s.status <> 'cancelled'"
        );
        conn.query_row(&sql, [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .unwrap_or((0, 0))
    };

    // Expenses by category (period).
    let expenses_where = match (&s, &e) {
        (Some(a), Some(b)) => format!("date >= '{a}' AND date <= '{b}' AND"),
        (Some(a), None) => format!("date >= '{a}' AND"),
        (None, Some(b)) => format!("date <= '{b}' AND"),
        (None, None) => String::new(),
    };
    let mut expense_rows = Vec::new();
    {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT COALESCE(ec.name_fr, 'Divers'), COALESCE(SUM(x.amount), 0)
                 FROM expenses x LEFT JOIN expense_categories ec ON x.category_id = ec.id
                 WHERE {expenses_where} 1=1 GROUP BY 1 ORDER BY 2 DESC"
            ))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok(serde_json::json!({
                    "label": row.get::<_, String>(0)?,
                    "amount": row.get::<_, i64>(1)?,
                }))
            })
            .map_err(|e| e.to_string())?;
        expense_rows.extend(rows.filter_map(|r| r.ok()));
    }
    drop(conn);

    // Cloud truck-trip totals (best-effort: the report still prints offline).
    let trucks = crate::cloudsync::cloud_cmds::cloud_stats_truck_trips(s.clone(), e.clone())
        .unwrap_or(serde_json::Value::Array(vec![]));

    Ok(serde_json::json!({
        "kpi": {
            "sales": stats.today_sales,
            "orders": stats.today_transactions_count,
            "expenses": stats.today_expenses,
            "returns": stats.returns_amount,
            "netRevenue": stats.net_revenue,
            "averageBasket": stats.average_basket,
            "lowStock": stats.low_stock_count,
            "outOfStock": stats.out_of_stock_count,
        },
        "familySales": fam_sales,
        "familyStock": fam_stock,
        "topDues": dues,
        "topDuesTotal": dues_total,
        "versements": { "count": v_count, "total": v_total },
        "expensesByCategory": expense_rows,
        "truckTrips": trucks,
    }))
}