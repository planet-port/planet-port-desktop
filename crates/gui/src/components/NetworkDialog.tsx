import { useMemo, useState } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import { QrCode } from 'lucide-react';
import { save } from '@tauri-apps/plugin-dialog';
import { api, asError } from '../api/client';
import type { NetworkEntry } from '../api/types';
import ConfirmDialog from './ConfirmDialog';
import CopyableValue from './CopyableValue';
import DrawerShell from './DrawerShell';
import QRShareSheet from './QRShareSheet';
import { useToast } from './Toaster';
import { Input } from './ui-x/Input';
import { Switch } from './ui-x/Switch';
import { serversToSlots, slotsToServers, slotsValid, type DnsSlots } from '../dns';
import { sortAddrsPreferV4 } from '../lib/addr';

/// 基线 .link 对译(styles.css 已删,本组件与 PlanetSettingsDialog 独占):
/// 卡内行内文字钮,负 margin 左撑 8px 对齐卡内 padding 缘,hover 抬 --panel 面底;
/// muted/禁用转 --muted 灰(基线 .link.muted/.link:disabled 同款)
const linkCls =
  '-mx-2 inline-flex min-h-7 w-fit cursor-pointer items-center rounded-[6px] border-none bg-transparent px-2 py-0.5 text-left transition-colors duration-[120ms] ease-[ease] focus-visible:outline-1 focus-visible:outline-solid focus-visible:outline-ring focus-visible:outline-offset-1 enabled:hover:bg-[var(--panel)] disabled:cursor-default disabled:text-[var(--muted)]';
/// 基线 .danger-row 对译(styles.css 已删,同上):居中红字删除行,
/// hover 淡红底(10% 混色)面反馈优先于下划线,禁用转 --off
const dangerRowCls =
  '-mx-2 cursor-pointer rounded-[6px] border-none bg-transparent px-2 py-1.5 text-center text-[13px] text-[var(--danger)] transition-colors duration-[120ms] ease-[ease] focus-visible:outline-1 focus-visible:outline-solid focus-visible:outline-ring focus-visible:outline-offset-1 enabled:hover:bg-[color:color-mix(in_srgb,var(--danger)_10%,transparent)] disabled:cursor-default disabled:text-[var(--off)]';

/// 停用清单匹配键:target/via 全等即同一条(daemon DisabledRoute 同口径,
/// 列表内同键重复行共享停用态)
function routeKey(r: { target: string; via: string | null }): string {
  return `${r.target}/${r.via ?? ''}`;
}

/// daemon mac 若为 12 位裸十六进制则补冒号小写(aa:bb:cc:dd:ee:ff),已带分隔原样
function formatMac(mac: string): string {
  return /^[0-9a-fA-F]{12}$/.test(mac) ? (mac.match(/.{2}/g) ?? []).join(':').toLowerCase() : mac;
}

/// 网络详情(布局同 iOS NetworkDetailView,全部即时生效无保存按钮):
/// 基础信息行(ID 行点击复制+二维码入口/MAC 可复制) + 分配地址逐行可复制
/// (IPv4 优先排序,2026-11-24 口径) +
/// 托管路由(target↔via 点击切换,直连不可切;ownSubnet 行开关锁定开启
/// 且禁用) +
/// DNS(模式即点即生效,custom 槽失焦且合法时自动应用,network 模式只读
/// 展示下发服务器) + 官方三设置开关(managed 关闭时其余置灰) +
/// 居中红字删除(=remove 彻底删除,断开保留配置走卡片开关)。广播/桥接两行不做(daemon NetworkEntry 未暴露)
export default function NetworkDialog({ row, onClose, onDone }: { row: NetworkEntry; onClose: () => void; onDone: () => void }) {
  const { t } = useTranslation();
  const toast = useToast();
  const qc = useQueryClient();
  /// 瞬时型弹层:内部持有 open,onClose 只翻 state 走退出动画,动画结束
  /// (ui-x/Dialog onClosed)才回调父层 onClose 清理(父层条件渲染才卸载)
  const [open, setOpen] = useState(true);
  const close = () => setOpen(false);
  const [allowManaged, setAllowManaged] = useState(row.allowManaged);
  const [allowGlobal, setAllowGlobal] = useState(row.allowGlobal);
  const [allowDefault, setAllowDefault] = useState(row.allowDefault);
  const [dnsMode, setDnsMode] = useState(row.dnsMode);
  const [slots, setSlots] = useState<DnsSlots>(() => serversToSlots(row.customDns));
  /// 已应用的 customDns(逗号连接串):custom 槽失焦时对比,有差异才发请求
  const [savedServers, setSavedServers] = useState(() => row.customDns.join(','));
  const [expandedRoutes, setExpandedRoutes] = useState<Set<number>>(new Set());
  /// 已停用路由键(target/via 全等,与 daemon 匹配口径一致):row 是打开时
  /// 快照,refetch 不更新 prop,停用态若无本地乐观翻转则开关视觉永不变;
  /// 全量替换的基准也须取本地态,否则连点第二条会把已停用的第一条覆盖回启用
  const [disabledRoutes, setDisabledRoutes] = useState<Set<string>>(
    () => new Set(row.managedRoutes.filter(r => r.disabled).map(routeKey)),
  );
  const [showQR, setShowQR] = useState(false);
  /// 断开态:daemon 对断开区网络 set 报 404,编辑控件整体禁用,
  /// footer 提示恢复后可编辑(动态字段缺失靠占位行数据天然为 '—'/空)
  const disconnected = row.status === 'DISCONNECTED';
  const [confirmDel, setConfirmDel] = useState(false);
  /// 网络二维码 = 网络 ID 纯文本(16 hex,与移动端扫码填 ID 互逆);
  /// data 身份须稳定——QRShareSheet 内部 useMemo 以 data 为依赖,内联编码会每渲染重置
  const qrData = useMemo(() => new TextEncoder().encode(row.nwid), [row.nwid]);

  /// 即时生效统一通道:单字段 PATCH,成功静默失效缓存(无成功 toast,
  /// 失败 toast + 调用方回滚本地态)
  const apply = useMutation({
    mutationFn: (body: {
      allowManaged?: boolean;
      allowGlobal?: boolean;
      allowDefault?: boolean;
      dnsMode?: string;
      customDns?: string[];
      routesDisabled?: { target: string; via: string | null }[];
    }) => api.setNetwork(row.nwid, body, row.planet),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ['networks'] });
      void qc.invalidateQueries({ queryKey: ['status'] });
    },
    onError: e => toast.error(asError(e)?.message ?? String(e)),
  });
  /// 直连路由(via=null)无第二形态,不进切换集合
  const toggleRoute = (i: number, via: string | null) => {
    if (!via) return;
    setExpandedRoutes(prev => {
      const next = new Set(prev);
      if (next.has(i)) next.delete(i);
      else next.add(i);
      return next;
    });
  };
  /// 每条路由启停(即时生效):routesDisabled 全量替换——以本地停用态为
  /// 基准翻转目标行,乐观翻转 + 失败回滚(与 routeVia 即时通道同级)。
  /// 本段网段行开关禁用,原件不触发点击,守卫兜底;rest 剔除本段网段行——
  /// 历史遗留的停用条目若原样回传会撞上 daemon 的 400,连其他路由也切不动
  const toggleRouteEnabled = (i: number, next: boolean) => {
    if (disconnected) return;
    const r = row.managedRoutes[i];
    if (r.ownSubnet) return;
    const entry = { target: r.target, via: r.via };
    const rest = row.managedRoutes
      .filter((x, j) => j !== i && !x.ownSubnet && disabledRoutes.has(routeKey(x)))
      .map(x => ({ target: x.target, via: x.via }));
    const prev = disabledRoutes;
    setDisabledRoutes(cur => {
      const n = new Set(cur);
      if (next) n.delete(routeKey(entry));
      else n.add(routeKey(entry));
      return n;
    });
    apply.mutate(
      { routesDisabled: next ? rest : [...rest, entry] },
      { onError: () => setDisabledRoutes(prev) },
    );
  };
  const setMode = (m: string) => {
    if (disconnected || m === dnsMode) return;
    const prev = dnsMode;
    setDnsMode(m);
    const servers = m === 'custom' && slotsValid(slots) ? slotsToServers(slots) : null;
    apply.mutate(
      servers ? { dnsMode: m, customDns: servers } : { dnsMode: m },
      {
        onSuccess: () => {
          if (servers) setSavedServers(servers.join(','));
        },
        onError: () => setDnsMode(prev),
      },
    );
  };
  /// custom 槽失焦:合法且有差异才应用(输入中间态不打请求)
  const applySlots = () => {
    if (disconnected || dnsMode !== 'custom' || !slotsValid(slots)) return;
    const servers = slotsToServers(slots);
    if (servers.join(',') === savedServers) return;
    apply.mutate({ dnsMode: 'custom', customDns: servers }, { onSuccess: () => setSavedServers(servers.join(',')) });
  };
  /// 开关即时生效:下一态由 Radix onCheckedChange(boolean) 给出(禁用态下
  /// 原件不触发点击,这里仍保留守卫兜底 allowDefaultLocked),失败回滚本地态
  const toggleAllowDefault = (next: boolean) => {
    if (disconnected || row.allowDefaultLocked) return;
    setAllowDefault(next);
    apply.mutate({ allowDefault: next }, { onError: () => setAllowDefault(!next) });
  };
  /// allowManaged 即时通道:off 时另两开关仅置灰不回滚(状态保持,重新
  /// on 后原样恢复);失败回滚自身
  const toggleAllowManaged = (next: boolean) => {
    if (disconnected) return;
    const prev = allowManaged;
    setAllowManaged(next);
    apply.mutate({ allowManaged: next }, { onError: () => setAllowManaged(prev) });
  };
  const toggleAllowGlobal = (next: boolean) => {
    if (disconnected || !allowManaged) return;
    const prev = allowGlobal;
    setAllowGlobal(next);
    apply.mutate({ allowGlobal: next }, { onError: () => setAllowGlobal(prev) });
  };
  const del = useMutation({
    mutationFn: () => api.removeNetwork(row.nwid, row.planet),
    onSuccess: () => {
      toast.ok(t('networks.removed'));
      onDone();
      setConfirmDel(false);
      close();
    },
    onError: e => toast.error(asError(e)?.message ?? String(e)),
  });

  return (
    <>
      {/* 详情弹层统一右侧抽屉(DrawerShell,2026-11-24 口径):瞬时型时序不变——
          内部持有 open,onClose 只翻 state 走退出动画,动画结束(onClosed)才回调
          父层清理 */}
      <DrawerShell open={open} onClose={close} onClosed={onClose} testId="network-detail">
          <header className="flex items-center justify-between pr-[30px]">
            <h3 className="m-0 text-sm font-medium truncate">{t('networks.detailTitle', { name: row.name ?? row.nwid })}</h3>
          </header>
          <section className="detail-section">
          <div className="kv">
            <span>{t('networks.id')}</span>
            <span className="kv-val">
              <CopyableValue text={row.nwid} />
              <button className="plain" aria-label={t('networks.qr')} title={t('networks.qr')} onClick={() => setShowQR(true)}><QrCode size={14} aria-hidden="true" /></button>
            </span>
          </div>
          <div className="kv"><span>{t('networks.name')}</span><span className="mono">{row.name ?? '-'}</span></div>
          <div className="kv">
            <span>{t('networks.statusLabel')}</span>
            <span className="mono">{t(`networks.statusMap.${row.status}`, { defaultValue: row.status })}</span>
          </div>
          <div className="kv"><span>{t('networks.type')}</span><span className="mono">{row.type}</span></div>
          <div className="kv">
            <span>{t('networks.mac')}</span>
            <CopyableValue text={formatMac(row.mac)} />
          </div>
          <div className="kv"><span>{t('networks.mtu')}</span><span className="mono">{row.mtu || '-'}</span></div>
        </section>
        <h4 className="group-title">{t('networks.addrs')}</h4>
        <section className="detail-section">
          {/* 接口行在地址行之前:设备面信息与数据面信息同组(卡片口径一致) */}
          <div className="kv">
            <span>{t('networks.iface')}</span>
            <span className="mono">{row.interface ?? '-'}</span>
          </div>
          {row.assignedAddrs.length === 0 ? (
            <div className="kv"><span>{t('networks.addrLabel', { index: 1 })}</span><span className="mono">-</span></div>
          ) : (
            sortAddrsPreferV4(row.assignedAddrs).map((a, i) => (
              <div className="kv" key={a}>
                <span>{t('networks.addrLabel', { index: i + 1 })}</span>
                <CopyableValue text={a} />
              </div>
            ))
          )}
        </section>
        <h4 className="group-title">{t('networks.routes')}</h4>
        <section className="detail-section">
          {row.managedRoutes.length === 0 ? (
            <div className="kv"><span>{t('networks.routeLabel', { index: 1 })}</span><span className="mono">-</span></div>
          ) : (
            row.managedRoutes.map((r, i) => {
              // 本段网段锁定开启(daemon ownSubnet 判定):停用它即切断网络本段。
              // 历史遗留的停用态不反映在视觉上(daemon 生效面同样豁免)
              const off = !r.ownSubnet && disabledRoutes.has(routeKey(r));
              return (
              <div className="kv" key={`${r.target}/${r.via ?? ''}/${i}`}>
                <span>{t('networks.routeLabel', { index: i + 1 })}</span>
                <span className="kv-val">
                  <button
                    className={`${linkCls} mono ${r.via && !off ? 'text-foreground' : 'text-[var(--muted)]'}`}
                    disabled={!r.via}
                    title={r.via ? t('networks.routeToggleHint') : t('networks.directRoute')}
                    onClick={() => toggleRoute(i, r.via)}
                  >
                    {expandedRoutes.has(i) && r.via ? `via ${r.via}` : r.target}
                  </button>
                  {r.ownSubnet ? (
                    // 禁用态 button 在 WebKit 下不触发 title,外包 span 承载提示
                    <span className="inline-flex" title={t('networks.ownRouteLocked')}>
                      <Switch checked disabled aria-label={t('networks.ownRouteLocked')} />
                    </span>
                  ) : (
                    <Switch
                      checked={!off}
                      onCheckedChange={(next: boolean) => toggleRouteEnabled(i, next)}
                      disabled={disconnected}
                      aria-label={t('networks.routeDisableHint', { target: r.target })}
                    />
                  )}
                </span>
              </div>
              );
            })
          )}
        </section>
        <h4 className="group-title">DNS</h4>
        <section className="detail-section">
          <div className="seg">
            {(['none', 'network', 'custom'] as const).map(m => (
              <button key={m} className={dnsMode === m ? 'active' : ''} disabled={disconnected} onClick={() => setMode(m)}>{t(`dns.mode.${m}`)}</button>
            ))}
          </div>
          {dnsMode === 'custom' && (
            <div className="dns-slots">
              {(['v4a', 'v4b', 'v6a', 'v6b'] as const).map(k => (
                <Input key={k} className="mono" placeholder={t(`dns.${k}`)} value={slots[k]}
                  disabled={disconnected}
                  onChange={e => setSlots({ ...slots, [k]: e.target.value })}
                  onBlur={applySlots}
                  onKeyDown={e => e.key === 'Enter' && (e.target as HTMLInputElement).blur()} />
              ))}
              {!slotsValid(slots) && <p className="field-error">{t('dns.invalid')}</p>}
            </div>
          )}
          {dnsMode === 'network' && (
            row.dnsServers.length > 0 ? (
              row.dnsServers.map(s => <span key={s} className="dns-net-server mono">{s}</span>)
            ) : (
              <span className="small">{t('networks.dnsPending')}</span>
            )
          )}
          <p className="section-foot">{t('networks.dnsFooter')}</p>
        </section>
        <section className="detail-section">
          <div className="kv">
            <span>{t('join.allowManaged')}</span>
            <Switch
              checked={allowManaged}
              onCheckedChange={toggleAllowManaged}
              disabled={disconnected}
              aria-label={t('join.allowManaged')}
            />
          </div>
          <p className="section-foot">{t('join.allowManagedOffFooter')}</p>
          <div className="kv">
            <span>{t('join.allowGlobal')}</span>
            <Switch
              checked={allowGlobal}
              onCheckedChange={toggleAllowGlobal}
              disabled={!allowManaged || disconnected}
              aria-label={t('join.allowGlobal')}
            />
          </div>
          <div className="kv">
            <span>{t('join.allowDefault')}</span>
            <Switch
              checked={allowDefault}
              onCheckedChange={toggleAllowDefault}
              disabled={!allowManaged || row.allowDefaultLocked || disconnected}
              aria-label={t('join.allowDefault')}
            />
          </div>
          <p className="section-foot">
            {disconnected
              ? t('networks.disconnectedHint')
              : row.allowDefaultLocked
                ? t('networks.allowDefaultLocked')
                : t('join.allowDefaultFooter')}
          </p>
        </section>
        <section className="detail-section">
          <button className={dangerRowCls} onClick={() => setConfirmDel(true)}>{t('networks.deleteNetwork')}</button>
        </section>
      </DrawerShell>
      {/* QRShareSheet/确认框与详情弹层平级(均经 portal 挂 body):
          点二维码遮罩只收二维码,不冒泡关闭详情 */}
      {showQR && (
        <QRShareSheet
          title={t('networks.qrTitle')}
          subtitle={row.name ?? row.nwid}
          data={qrData}
          onCopy={() => {
            void navigator.clipboard.writeText(row.nwid);
            toast.ok(t('common.copied'));
          }}
          onDismiss={() => setShowQR(false)}
          onSave={async dataUrl => {
            const path = await save({ defaultPath: `${row.nwid}.png` });
            if (!path) return;
            // dataURL → bytes → write_file_bytes(base64 部分经 atob 解码)
            const b64 = dataUrl.slice(dataUrl.indexOf(',') + 1);
            const bytes = Uint8Array.from(atob(b64), c => c.charCodeAt(0));
            await api.writeBytes(path, bytes);
            toast.ok(t('common.saved'));
          }}
        />
      )}
      {confirmDel && (
        <ConfirmDialog
          open
          title={t('networks.deleteNetwork')}
          message={t('networks.deleteConfirm', { id: row.nwid })}
          confirmLabel={t('networks.deleteNetwork')}
          danger
          onConfirm={() => del.mutate()}
          onCancel={() => setConfirmDel(false)}
        />
      )}
    </>
  );
}
