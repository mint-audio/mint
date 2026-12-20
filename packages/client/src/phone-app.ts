import * as z from "zod";

const offer = z.object({ version: z.string(), build: z.number().int().positive(), bytes: z.number().nonnegative() });
/** The apps a Mint server offers, from `PHONE_APP`; null for those it doesn't have. Older servers only know Android. */
export const phoneApp = z.object({ android: offer.nullable(), windows: offer.nullish() });
export type PhoneApp = z.infer<typeof phoneApp>;

export const PHONE_APP = "/api/app";
export const ANDROID_APP = "/api/app/android";
export const WINDOWS_APP = "/api/app/windows";

/** The build to offer an app that is build `own`. One that doesn't know its own build, such as a preview, is left alone. */
export function newerBuild(own: string | number | undefined, answer: unknown, system: keyof PhoneApp = "android"): number | null {
  const offered = phoneApp.safeParse(answer).data?.[system]?.build;
  return offered && Number(own) > 0 && offered > Number(own) ? offered : null;
}
