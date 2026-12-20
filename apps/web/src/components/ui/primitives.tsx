import clsx from "clsx";
import * as React from "react";
import type {
  ButtonHTMLAttributes,
  InputHTMLAttributes,
  ReactNode,
} from "react";
import { useId } from "react";
import { alsoLabel, bestAlso, type Also } from "@mint/client/plugin-links";

const buttonVariants = {
  primary: "ui-primary bg-action text-action-ink hover:bg-action-strong",
  secondary: "bg-elevated text-fg hover:bg-hover",
  quiet: "bg-transparent text-muted hover:bg-surface hover:text-fg",
  danger: "bg-danger/15 text-danger hover:bg-danger/25",
} as const;

const buttonSizes = {
  sm: "min-h-11 px-3 text-sm",
  md: "min-h-11 px-4 text-sm",
  lg: "min-h-12 px-6 text-base",
} as const;

export type ButtonVariant = keyof typeof buttonVariants;
export type ButtonSize = keyof typeof buttonSizes;

export function Button({
  variant = "primary",
  size = "md",
  loading = false,
  className,
  disabled,
  children,
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: ButtonVariant;
  size?: ButtonSize;
  loading?: boolean;
}) {
  return (
    <button
      {...props}
      disabled={disabled || loading}
      aria-busy={loading || undefined}
      className={clsx(
        "ui-control inline-flex items-center justify-center gap-2 rounded-control font-semibold transition-colors duration-standard disabled:cursor-not-allowed disabled:opacity-55",
        buttonVariants[variant],
        buttonSizes[size],
        className,
      )}
    >
      {children}
    </button>
  );
}

export function Input({
  label,
  name,
  hint,
  error,
  className,
  id,
  ...props
}: InputHTMLAttributes<HTMLInputElement> & {
  label: ReactNode;
  name: string;
  hint?: ReactNode;
  error?: ReactNode;
}) {
  const generatedId = useId();
  const inputId = id ?? `input-${name}-${generatedId}`;
  const hintId = `${inputId}-hint`;
  const errorId = `${inputId}-error`;
  const describedBy = [props["aria-describedby"], error ? errorId : hint ? hintId : undefined]
    .filter(Boolean)
    .join(" ") || undefined;

  return (
    <div className={className}>
      <label htmlFor={inputId} className="mb-1.5 block text-sm font-semibold text-fg">
        {label}
      </label>
      <input
        {...props}
        id={inputId}
        name={name}
        aria-invalid={error ? true : props["aria-invalid"]}
        aria-describedby={describedBy}
        className={clsx(
          "ui-field min-h-11 w-full rounded-control bg-elevated px-4 text-fg placeholder:text-faint ring-1 transition-colors duration-standard focus-visible:ring-2 focus-visible:ring-action",
          error ? "ring-danger" : "ring-line hover:ring-faint",
        )}
      />
      {error ? (
        <p id={errorId} className="mt-1.5 text-sm text-danger">{error}</p>
      ) : hint ? (
        <p id={hintId} className="mt-1.5 text-sm text-muted">{hint}</p>
      ) : null}
    </div>
  );
}

export function Badge({
  tone = "neutral",
  className,
  children,
}: {
  tone?: "neutral" | "positive" | "warning" | "danger";
  className?: string;
  children: ReactNode;
}) {
  const tones = {
    neutral: "bg-elevated text-muted",
    positive: "bg-success/15 text-success",
    warning: "bg-warn/15 text-warn",
    danger: "bg-danger/15 text-danger",
  } as const;
  return (
    <span className={clsx("inline-flex min-h-6 items-center gap-1.5 rounded-full px-2.5 text-xs font-semibold leading-none [&>svg]:shrink-0", tones[tone], className)}>
      {children}
    </span>
  );
}

/** A small tag where another source also has a song or an album, such as "Lossless in CloudBox". */
export function AlsoMark({ also, className }: { also?: readonly Also[] | null; className?: string }) {
  const best = bestAlso(also ?? []);
  return best && <span title={also!.map(alsoLabel).join(", ")} className={clsx("mr-1.5 inline-block rounded-[3px] border border-current px-1 py-px align-[1px] text-[10px] font-bold leading-none text-muted", className)}>{alsoLabel(best)}</span>;
}

/** The small E beside an explicit song. */
export const ExplicitMark = () => <span role="img" aria-label="Explicit" title="Explicit"
  className="mr-1.5 inline-grid size-3.5 place-items-center rounded-[3px] bg-muted align-[2px] text-[9px] font-bold leading-none text-bg">E</span>;

export function Skeleton({ className }: { className?: string }) {
  return (
    <span
      aria-hidden="true"
      className={clsx("block animate-pulse rounded-control bg-elevated motion-reduce:animate-none", className)}
    />
  );
}

