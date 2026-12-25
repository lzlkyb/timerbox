import { useState } from "react";
import type { AdminBillingOrder } from "../../api";
import { fmtDateTime, monthsLabel, orderStatusLabel, yuan } from "./membershipModel";

interface Props {
  orders: AdminBillingOrder[] | null;
  query: string;
  search: (query: string) => void;
  refund: (order: AdminBillingOrder) => void;
  claim: (order: AdminBillingOrder) => void;
  loading: boolean;
}

export default function AdminOrders({ orders, query, search, refund, claim, loading }: Props) {
  const [draft, setDraft] = useState(query);
  const [status, setStatus] = useState("");
  const rows = orders?.filter(o => !status || o.status === status);
  return (
    <>
      <div className="cloud-admin-panel-head">
        <div><h2>最近订单</h2><p>按订单号或邮箱查询，状态筛选仅作用于本次返回的记录。</p></div>
      </div>
      <form className="cloud-admin-list-tools" onSubmit={e => { e.preventDefault(); search(draft.trim()); }}>
        <input type="search" placeholder="订单号或邮箱" aria-label="搜索订单" value={draft} onChange={e => setDraft(e.target.value)} />
        <button className="btn btn-primary btn-sm" disabled={loading}>搜索</button>
        <select aria-label="筛选订单状态" value={status} onChange={e => setStatus(e.target.value)}>
          <option value="">全部状态</option>
          {["pending", "paid", "partial", "closed_refund_due", "cancelled", "expired", "refunded"].map(s =>
            <option key={s} value={s}>{orderStatusLabel(s)}</option>)}
        </select>
        {(draft || query || status) && <button className="btn btn-ghost btn-sm" type="button" onClick={() => {
          setStatus(""); setDraft(""); if (query) search("");
        }}>清空</button>}
        {rows && <span>{rows.length} / {orders?.length} 笔</span>}
      </form>
      {loading && <p className="cloud-center-empty" role="status">正在读取订单…</p>}
      {!loading && rows?.length === 0 && <p className="cloud-center-empty">{query || status ? "没有匹配的订单。" : "还没有订单。"}</p>}
      {!loading && rows?.map(o => (
        <article key={o.order_no} className="admin-order">
          <header><code>{o.order_no}</code><span className={"secondary-badge " + (o.status === "paid" ? "ok" : o.status === "pending" || o.status === "partial" ? "warn" : "")}>{orderStatusLabel(o.status)}</span><time>{fmtDateTime(o.created_at)} 下单</time></header>
          <div className="admin-order-line">
            <div><strong>{o.email}</strong><small>#{o.tenant_id} · {o.tier_name} · {monthsLabel(o.months)}{o.price_kind === "first" && " · 首购"}</small></div>
            <div><strong>到账 {o.paid_cents == null ? "—" : yuan(o.paid_cents)}</strong><small>应付 {yuan(o.pay_cents)}</small></div>
            <div className="admin-actions">
              <button className="btn btn-ghost btn-sm" onClick={() => claim(o)}>认领明细</button>
              {o.status === "paid" && <button className="btn btn-ghost btn-sm" onClick={() => refund(o)}>登记退款</button>}
            </div>
          </div>
          {(o.pay_trade_no || o.paid_at) && <small>渠道交易号 {o.pay_trade_no || "—"}{o.paid_at ? " · " + fmtDateTime(o.paid_at) + " 支付" : ""}</small>}
          {o.status === "partial" && <small>待补 {o.paid_cents == null ? "—" : yuan(Math.max(0, o.pay_cents - o.paid_cents))}{o.partial_deadline ? " · 截止 " + fmtDateTime(o.partial_deadline) : ""}</small>}
          {!!o.overpay_cents && <small>多付 {yuan(o.overpay_cents)}</small>}
          {(o.closed_at || o.close_reason) && <small>关闭于 {o.closed_at ? fmtDateTime(o.closed_at) : "—"} · {o.close_reason}</small>}
        </article>
      ))}
    </>
  );
}
