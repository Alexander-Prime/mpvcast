/** Joins the class names that are set, skipping false, null and undefined. */
export const classes = (...names) => names.filter(Boolean).join(" ");
