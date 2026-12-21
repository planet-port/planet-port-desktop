import { useState } from 'react';
import DrawerShell from './DrawerShell';
import { Row, RowCheck, SectionCard } from './ui-x/Section';

/// iOS 设置下级选择页通用形态:选项行 + 右侧对勾,点击即选即生效。
/// 上级是「值行 + chevron」,本层是二层抽屉(遮罩/关闭钮返回上级,与上级抽屉层叠)。
/// onPick 返回 true 表示已处理并关闭;返回 false 保持打开(交上级流程)。
/// 容器统一右侧抽屉(DrawerShell,2026-11-24 口径):瞬时型时序——内部持有
/// open,onClose 只翻 state 走退出动画,动画结束(onClosed)才回调父层 onClose
/// 清理(父层条件渲染才卸载)。选项行/勾选标走 ui-x/Section。
export default function CheckListSheet({
  title, options, value, onPick, onClose, testId,
}: {
  title: string;
  options: { value: string; label: string; disabled?: boolean }[];
  value: string;
  onPick: (v: string) => boolean;
  onClose: () => void;
  testId?: string;
}) {
  const [open, setOpen] = useState(true);
  const close = () => setOpen(false);
  return (
    <DrawerShell open={open} onClose={close} onClosed={onClose} testId={testId}>
      <header className="flex items-center justify-between pr-8">
        <h3 className="m-0 text-sm font-medium">{title}</h3>
      </header>
      <SectionCard>
        {options.map(o => (
          <Row
            key={o.value}
            label={o.label}
            chevron={false}
            data-testid={testId ? `${testId}-${o.value}` : undefined}
            disabled={o.disabled}
            onClick={() => { if (onPick(o.value)) close(); }}
          >
            {value === o.value && <RowCheck />}
          </Row>
        ))}
      </SectionCard>
    </DrawerShell>
  );
}
