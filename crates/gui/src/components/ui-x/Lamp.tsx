import { cn } from '@/lib/utils';

export type LampState = 'on' | 'off' | 'waiting' | 'warn' | 'error';

/// 泊位灯:全站唯一的状态灯(顶栏 daemon、行星分组头、网络卡、工具带共用)。
/// 8px 方灯、2px 圆角、不发光——亮暗由色阶承担,深度不加 glow。
/// on=通(--lamp 青)、off=断(--off 灰)、waiting=在等授权(--warn 黄 + 呼吸)、
/// warn=冲突/设备异常(--warn 黄,常亮)、error=被拒/失败(--danger 红)。
/// 呼吸只给 waiting:它是可能长时间停留的"正在进行"态,其余状态都是稳态。
const color: Record<LampState, string> = {
  on: 'bg-lamp',
  off: 'bg-off',
  waiting: 'animate-pulse bg-warn',
  warn: 'bg-warn',
  error: 'bg-destructive',
};

export function Lamp({ state, className }: { state: LampState; className?: string }) {
  return (
    <span
      className={cn('inline-block h-2 w-2 flex-none rounded-[2px]', color[state], className)}
      aria-hidden="true"
    />
  );
}
