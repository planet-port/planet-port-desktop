import { ANIMAL_SVGS, animalFor, colorFor } from '../icons/planetIcon';
import { cn } from '@/lib/utils';

/// 行星图标:底色圆角块 + 白色动物剪影(svg fill=#fff,不做反色)。
/// inline-flex 居中、不缩、白字、img 60%;默认 12px 圆角(大图标档),
/// 分组头/设置行内由调用方传 className 收 6px(控件档)
export function PlanetIconView({ icon, color, name, id, size = 72, className }: {
  icon?: string | null; color?: string | null; name: string; id: string; size?: number; className?: string;
}) {
  const animal = animalFor(icon, name);
  const src = ANIMAL_SVGS[animal];
  return (
    <span
      className={cn(
        'inline-flex flex-none items-center justify-center rounded-xl text-xs text-white',
        className,
      )}
      style={{ width: size, height: size, background: colorFor(color, id) }}
      data-testid="planet-icon"
    >
      {src ? <img src={src} alt={animal} className="h-3/5 w-3/5" /> : animal}
    </span>
  );
}

export default PlanetIconView;
