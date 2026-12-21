import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react';
import { X } from 'lucide-react';
import { Dialog as SheetPrimitive } from 'radix-ui';
import { cn } from '@/lib/utils';

/// 项目右侧抽屉:包 Radix Dialog 原语(shadcn 原件 ui/sheet.tsx 的同一底层,
/// 原件零改动)。不经 ui/sheet.tsx 组合:SheetContent 不向其内部 Overlay/
/// Portal 透传 props,多层堆叠所需的逐层 z-index(遮罩 30+layer / 抽屉
/// 31+layer)与 --stack 内推 offset 无法经 SheetContent 注入(单独取用
/// SheetPortal/SheetOverlay 组合虽可行,Content 仍须原语直构,链路割裂);
/// 且 Radix Presence 只认 keyframes 动画、接管不了 transition 卸载时序,
/// 两拍动画的卸载控制必须自持——故整层按原件同源原语在封装层重排。
/// 对译基线 .drawer-mask/.drawer 全系(styles.css 已删):
/// 多层堆叠:--stack 反向序(最新层 0 贴右,底层逐层 translate -44px 内推露左缘,
/// 被上层遮罩压暗);--layer 挂载序管 z-index(遮罩 30+layer、抽屉 31+layer,
/// 后挂居上)。兄弟抽屉增删由 MutationObserver 监听 body childList 重排,
/// 关闭动画期尚未卸载的层仍占位。Radix Portal 在 layout effect 后的下一轮
/// commit 才挂出内容,故抽屉元素经回调 ref 落 state、重排 effect 以其为依赖
/// (首帧 effect 拿不到节点,依赖 mounted 会扑空)。
/// 动画:进出同 250ms——挂载先以 data-state=closed(translate 全量右移)入树,
/// 16ms 双帧后翻 open 触发 translate 过渡滑入;关闭立即撤 open(data-state
/// =closed 平滑滑出),250ms(jsdom 无 transition,定时兜底)后卸载并回调
/// onClosed。onClosed 在真正卸载那一刻回调——瞬时型弹层由父层条件渲染控制
/// 卸载,父层只能凭它清理状态,否则 onClose 一触发组件即被卸载,滑出被砍。
/// Radix 侧保留 portal、Esc 与 outside-press 关闭(均经 onOpenChange 收敛
/// 到 onClose);modal={false} 与 ui-x/Dialog 同口径:窗口视口本就固定,滚动
/// 锁/焦点圈定无意义,且 modal 默认值会触发 react-remove-scroll 给 body 注入
/// data-scroll-locked 锁定样式——WKWebView(真机 2026-11-24 证实)下 has-bg
/// 自定义背景随 drawer 打开整体消失;modal=false 下 Radix 不挂 Overlay,
/// 遮罩自渲染(纯视觉层,点击关闭由 Content 的 DismissableLayer 承担)。
/// 开启焦点经 onOpenAutoFocus preventDefault 归还调用方(基线由表单
/// autoFocus 定焦点,否则 Radix 默认抢焦到壳内关闭钮)。关闭动画期
/// (data-state=closed)遮罩/抽屉 pointer-events:none,防窗口内误触;16ms
/// 进入帧内 Radix 受控 open 未翻转,关闭钮/Esc 天然不可达,与浏览器可点窗口
/// 一致。forceMount 挂在 Portal 上透传 Overlay/Content:退出动画期间元素保持
/// 挂载,卸载时机由本层定时器独占(Radix Presence 只认 keyframes 动画,对
/// transition 无效,不能替行卸载时序)。关闭钮文案经 closeLabel 注入(封装层
/// 不做 i18n,shadcn 原件同口径),几何/配色定格基线 .drawer-close(28px 面底
/// 描边方块)。宽度由容器定而非内容:默认 400px(w-fit 会让宽度随最长不可断行
/// 内容漂移,同一详情页断开/连接态宽度不一致);wide 档给多列表格(节点表)。

const sheetOverlayClasses = cn(
  // 遮罩:全屏 rgba(0,0,0,0.25),z-index 随 --layer(30+layer);透明度过渡
  // 承载淡入/淡出(基线 .drawer-mask.fade)
  'fixed inset-0 z-[calc(30_+_var(--layer,_0))] bg-[rgba(0,0,0,0.25)]',
  'opacity-0 transition-opacity duration-[250ms] ease-snappy data-[state=open]:opacity-100',
  'data-[state=closed]:pointer-events-none',
);

const sheetContentClasses = cn(
  // 几何:右侧全高;多层内推 44px/层由 translate 承担
  // (动画 right 等布局属性在弱设备上会抖,统一走 transform);z-index 31+layer;
  // 内容纵排 gap 12px、padding 16px、纵向滚动
  'fixed inset-y-0 right-0 z-[calc(31_+_var(--layer,_0))]',
  'flex flex-col gap-3 overflow-y-auto p-4',
  // 面底/左缘 hairline/单侧投影(基线 .drawer)
  'bg-[var(--panel-2)] border-l border-l-[color:var(--border)] shadow-[-8px_0_24px_rgba(0,0,0,0.12)] outline-none',
  // 滑入滑出:open 停在 -44px×层号,closed 从该位再右移一个身位
  'translate-x-[calc(var(--stack,0)*-44px)] transition-translate duration-[250ms] ease-snappy data-[state=closed]:translate-x-[calc(100%_+_var(--stack,0)_*_-44px)]',
  'data-[state=closed]:pointer-events-none',
);

const sheetCloseClasses = cn(
  // 右上角统一关闭钮:裸图标钮(与顶栏动作钮同款),hover 显面
  'absolute top-2 right-2 inline-flex size-7 items-center justify-center p-0 cursor-pointer',
  'rounded-[6px] border border-transparent bg-transparent text-muted-foreground',
  'transition-colors duration-[120ms] ease-snappy',
  'hover:bg-panel-3 hover:text-foreground',
  'focus-visible:outline-1 focus-visible:outline-solid focus-visible:outline-ring focus-visible:outline-offset-1',
);

export function Sheet({
  open,
  onClose,
  onClosed,
  testId,
  wide = false,
  closeLabel = 'Close',
  children,
}: {
  open: boolean;
  onClose: () => void;
  onClosed?: () => void;
  testId?: string;
  /** 宽档:多列表格用(对齐原 760px 宽档语义,窄窗留 40px 边);默认 400px */
  wide?: boolean;
  closeLabel?: string;
  children: ReactNode;
}) {
  const [mounted, setMounted] = useState(open);
  const [entered, setEntered] = useState(false);
  const [stack, setStack] = useState(0);
  const [layer, setLayer] = useState(0);
  /// 抽屉元素经回调 ref 落 state(Radix Portal 延迟一轮 commit,见头注释)
  const [el, setEl] = useState<HTMLElement | null>(null);
  /// onClosed 存 ref:父层常传内联箭头函数,新引用不应重置卸载定时
  const onClosedRef = useRef(onClosed);
  useEffect(() => {
    onClosedRef.current = onClosed;
  }, [onClosed]);
  useEffect(() => {
    if (open) {
      setMounted(true);
      const id = window.setTimeout(() => setEntered(true), 16);
      return () => window.clearTimeout(id);
    }
    setEntered(false);
    const id = window.setTimeout(() => {
      setMounted(false);
      onClosedRef.current?.();
    }, 250);
    return () => window.clearTimeout(id);
  }, [open]);
  /// 层号在抽屉真正挂出后才可取(依赖 el,Portal 二轮 commit 后触发)
  useEffect(() => {
    if (!el) return;
    const restack = () => {
      const drawers = Array.from(document.querySelectorAll('aside[data-slot="sheet-content"]'));
      const i = Math.max(0, drawers.indexOf(el));
      setLayer(i);
      setStack(drawers.length - 1 - i);
    };
    restack();
    const mo = new MutationObserver(restack);
    mo.observe(document.body, { childList: true });
    return () => mo.disconnect();
  }, [el]);
  if (!mounted) return null;
  return (
    <SheetPrimitive.Root
      open={entered}
      onOpenChange={next => {
        if (!next) onClose();
      }}
      modal={false}
    >
      <SheetPrimitive.Portal forceMount>
        {/* 遮罩自渲染:modal=false 下 Radix 不挂 Overlay。关闭走 onClick 直达
            本层 onClose——outside-press 通道已在 Content 侧按多层规则拦截,
            遮罩点击须自带关闭;层叠时最新层遮罩 z 最高,点击即关最顶层 */}
        <div
          data-slot="sheet-overlay"
          // data-state 须手动挂:自渲染层不在 Radix 状态通道里,漏挂则
          // data-[state=open]:opacity-100 永不生效,遮罩全程透明不可见
          data-state={entered ? 'open' : 'closed'}
          className={sheetOverlayClasses}
          style={{ '--layer': layer } as CSSProperties}
          onClick={onClose}
        />
        <SheetPrimitive.Content
          asChild
          onOpenAutoFocus={e => e.preventDefault()}
          onInteractOutside={e => {
            // 多层堆叠的逐层关闭:交互落在任何抽屉(含其他层)或遮罩上都不算
            // 本层的 outside——Radix 非 modal 层各自独立判定 outside,不拦的话
            // 关内层时外层一并 dismiss(2026-11-25 用户实测:关二维码连详情
            // 一起关)。本层遮罩的点击同样在此拦下,其关闭由遮罩 onClick 承担
            const target = e.target as Element | null;
            if (target?.closest('aside[data-slot="sheet-content"], div[data-slot="sheet-overlay"]')) {
              e.preventDefault();
            }
          }}
        >
          <aside
            ref={setEl}
            data-slot="sheet-content"
            data-testid={testId}
            className={cn(sheetContentClasses, wide ? 'w-[min(760px,calc(100vw-40px))]' : 'w-[400px] max-w-full')}
            style={{ '--stack': stack, '--layer': layer } as CSSProperties}
          >
            <SheetPrimitive.Close className={sheetCloseClasses} aria-label={closeLabel}>
              <X size={16} strokeWidth={1.5} aria-hidden="true" />
            </SheetPrimitive.Close>
            {children}
          </aside>
        </SheetPrimitive.Content>
      </SheetPrimitive.Portal>
    </SheetPrimitive.Root>
  );
}
