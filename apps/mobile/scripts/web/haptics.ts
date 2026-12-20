// Web preview only: no haptic engine in the browser.
export const ImpactFeedbackStyle = { Light: "light", Medium: "medium", Heavy: "heavy", Soft: "soft", Rigid: "rigid" } as const;
export const NotificationFeedbackType = { Success: "success", Warning: "warning", Error: "error" } as const;
export async function selectionAsync() {}
export async function impactAsync(_style?: unknown) {}
export async function notificationAsync(_type?: unknown) {}
