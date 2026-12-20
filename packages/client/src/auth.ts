import * as z from "zod";

export const accountSchema = z.object({ id: z.uuid(), name: z.string(), email: z.email() });
export type Account = z.infer<typeof accountSchema>;
