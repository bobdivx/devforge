import { BOT_COLORS } from '../../lib/assistant';

const PATHS: Record<string, string> = {
  pebble: 'M32 6C46 4 58 16 58 32C58 48 46 60 32 58C16 56 6 46 8 30C10 14 18 8 32 6Z',
  tile: 'M14 10H50C54 10 58 14 58 18V46C58 50 54 54 50 54H14C10 54 6 50 6 46V18C6 14 10 10 14 10Z',
  gem: 'M32 4L58 32L32 60L6 32Z',
  spark: 'M32 4L38 24L58 32L38 40L32 60L26 40L6 32L26 24Z',
  bloom:
    'M32 8C36 8 40 14 40 20C46 16 54 18 56 24C58 30 52 36 46 36C52 40 54 50 48 54C42 58 34 52 32 46C30 52 22 58 16 54C10 50 12 40 18 36C12 36 6 30 8 24C10 18 18 16 24 20C24 14 28 8 32 8Z',
  heart: 'M32 54C18 44 8 34 8 22C8 14 14 8 22 8C26 8 30 10 32 14C34 10 38 8 42 8C50 8 56 14 56 22C56 34 46 44 32 54Z',
  drop: 'M32 6C32 6 52 28 52 40C52 52 43 58 32 58C21 58 12 52 12 40C12 28 32 6 32 6Z',
  capsule: 'M20 14H44C52 14 58 22 58 32C58 42 52 50 44 50H20C12 50 6 42 6 32C6 22 12 14 20 14Z',
  peak: 'M32 6L58 54H6Z',
  house: 'M32 6L58 28V56H6V28Z',
  burst: 'M32 4L37 22L54 14L44 30L60 36L42 40L48 58L32 46L16 58L22 40L4 36L20 30L10 14L27 22Z',
  hex: 'M32 4L56 18V46L32 60L8 46V18Z',
};

export function BotGlyph({
  shape,
  color,
  size = 48,
}: {
  shape: string;
  color: string;
  size?: number;
}) {
  const fill = BOT_COLORS[color] || BOT_COLORS.teal;
  const d = PATHS[shape] || PATHS.pebble;
  return (
    <svg width={size} height={size} viewBox="0 0 64 64" aria-hidden="true">
      <path d={d} fill={fill} />
      <rect x="25" y="22" width="5" height="13" rx="2.5" fill="#161616" />
      <rect x="34" y="22" width="5" height="13" rx="2.5" fill="#161616" />
    </svg>
  );
}
