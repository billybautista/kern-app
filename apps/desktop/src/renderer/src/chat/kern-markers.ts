/** A line the agent writes for `kernd`, not for the reader. */
const KERN_MARKERS = /^[ \t]*\[\[kern:(?:tasks?|remember:[^\n]*?)\]\][ \t]*$/gm;

/** The message as the reader sees it, without the lines meant for `kernd`. */
export function withoutKernMarkers(text: string): string {
  return text.replace(KERN_MARKERS, "").trimEnd();
}
