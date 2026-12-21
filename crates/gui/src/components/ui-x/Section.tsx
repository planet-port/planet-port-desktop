import type { ComponentProps, ReactNode } from 'react';
import { Check, ChevronRight } from 'lucide-react';
import { cn } from '@/lib/utils';

/// 设置卡体系(macOS 系统设置 / iOS Form 范式)的单一实现,抽屉与弹层共用:
///   GroupTitle 卡外裸文字标题 → SectionCard 卡片 → Row 行(label + 值区) → SectionFoot 组尾说明。
/// 之前 .drawer-section/.kv 与各组件内复制的 Tailwind 常量三套并存,全部收敛到这里。
/// 几何:卡 8px 圆角 + 1px 边 + 2px 8px 内衬;行盒负 margin 撑满卡内宽(文字起点卡内 16px),
/// 分隔线挂在后续行的 ::before 上、从文字起点缩进,由 SectionCard 的后代选择器统一下发。

const card =
  'relative flex flex-col rounded-md border border-border-2 bg-panel-3 px-2 py-0.5 [&>*]:relative [&>*+*::before]:absolute [&>*+*::before]:top-0 [&>*+*::before]:left-4 [&>*+*::before]:right-0 [&>*+*::before]:border-t [&>*+*::before]:border-[color:var(--border-soft)] [&>*+*::before]:content-[""]';

export function SectionCard({ className, ...props }: ComponentProps<'section'>) {
  return <section className={cn(card, className)} {...props} />;
}

/// 卡外组标题:抽屉纵向 gap 12 下负 margin 贴近本卡(净距 6)、与上一组拉开
export function GroupTitle({ className, ...props }: ComponentProps<'h4'>) {
  return <h4 className={cn('mt-0.5 -mb-1.5 mr-2 text-xs font-medium text-muted-foreground', className)} {...props} />;
}

/// 组尾说明(可跨多行)
export function SectionFoot({ className, ...props }: ComponentProps<'p'>) {
  return <p className={cn('m-0 mt-0.5 text-xs text-faint', className)} {...props} />;
}

const rowBase = 'flex w-full items-center justify-between gap-3 -mx-2 px-2 py-1.5 text-[13px]';
const rowButton =
  'group cursor-pointer border-0 bg-transparent text-left rounded-[6px] transition-colors duration-[120ms] ease-snappy enabled:hover:bg-row-hover focus-visible:outline-1 focus-visible:outline-solid focus-visible:outline-ring focus-visible:outline-offset-1 disabled:cursor-default';

type RowProps = {
  /** 左侧标签(主文字色);不传则行内只有值区(如图标选择行) */
  label?: ReactNode;
  /** 右侧值区内容 */
  children?: ReactNode;
  /** 传入即整行渲染为 button,默认带尾部 chevron */
  onClick?: () => void;
  /** 强制显隐尾部 chevron;默认:有 onClick 则显示 */
  chevron?: boolean;
  /** 值区按 mono 右对齐渲染(机器值:ID/地址/版本/时间) */
  mono?: boolean;
  testId?: string;
  className?: string;
  valueClass?: string;
} & Omit<ComponentProps<'button'>, 'onClick' | 'className' | 'children'>;

export function Row({ label, children, onClick, chevron, mono, testId, className, valueClass, ...rest }: RowProps) {
  const value = (
    <span className={cn('inline-flex min-w-0 items-center justify-end gap-1.5', valueClass)}>
      {mono ? <span className="font-mono break-all text-right">{children}</span> : children}
    </span>
  );
  if (onClick) {
    return (
      <button type="button" className={cn(rowBase, rowButton, className)} onClick={onClick} data-testid={testId} {...rest}>
        {label != null && <span className="shrink-0 text-foreground">{label}</span>}
        {value}
        {(chevron ?? true) && <Chevron />}
      </button>
    );
  }
  return (
    <div className={cn(rowBase, className)} data-testid={testId}>
      {label != null && <span className="shrink-0 text-foreground">{label}</span>}
      {value}
    </div>
  );
}

/// 行入口 chevron(值行/诊断入口):faint 色,hover 行时随行文字提亮
export function Chevron({ className }: { className?: string }) {
  return (
    <ChevronRight
      size={16}
      strokeWidth={1.5}
      aria-hidden="true"
      className={cn('shrink-0 text-faint group-hover:text-muted-foreground', className)}
    />
  );
}

/// 勾选态(下级选择页):选中行右侧 primary 色对勾
export function RowCheck() {
  return <Check size={16} strokeWidth={1.5} aria-hidden="true" className="shrink-0 text-primary" />;
}
