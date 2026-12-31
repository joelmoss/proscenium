import styles from "./Badge.module.css";

export default function Badge({ priority }) {
  return <span className={`${styles.badge} ${styles[`priority_${priority}`]}`}>{priority}</span>;
}
