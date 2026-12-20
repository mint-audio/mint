import Link from "@/browser/link";
import { useTheme } from "@/lib/theme";

export function MintMark({ className = "size-7" }: { className?: string }) {
  const { mark } = useTheme().theme.app;
  if (mark) return <svg viewBox="0 0 32 32" className={className} aria-hidden>
    <text x="16" y={mark.length > 2 || /\p{Emoji_Presentation}|\uFE0F/u.test(mark) ? 26 : 23} textAnchor="middle" fill="var(--color-mint)" fontWeight="700"
      fontSize={/\p{Emoji_Presentation}|\uFE0F/u.test(mark) ? 27 : Math.min(24, 34 / mark.length)}>{mark}</text>
  </svg>;
  return (
    <svg viewBox="0 0 32 32" className={className} aria-hidden>
      <circle cx="16" cy="16" r="16" fill="var(--color-mint)" />
      <path d="M9 21.5c0-6.6 4.6-11.2 14-11.5-.2 9.4-4.9 14-11.5 14-.9 0-1.7-.1-2.5-.3Z" fill="var(--color-mint-ink)" />
      <path d="M9.5 22.5 17 15" stroke="var(--color-mint)" strokeWidth="1.6" strokeLinecap="round" />
    </svg>
  );
}

export function Logo({ iconOnly = false, href = "/" }: { iconOnly?: boolean; href?: string }) {
  const { name } = useTheme().theme.app;
  return (
    <Link href={href} className="flex items-center gap-2 font-heading text-lg font-bold tracking-tight">
      <MintMark />
      <span className={iconOnly ? "hidden lg:inline" : undefined}>{name}</span>
    </Link>
  );
}
