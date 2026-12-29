import { memo } from "react";
import Badge from "./Badge.jsx";
import styles from "./Card.module.css";
import { useDispatch } from "./store.jsx";

export default memo(function Card({ card }) {
  const dispatch = useDispatch();

  return (
    <button
      type="button"
      className={styles.card}
      onClick={() => dispatch({ type: "select", id: card.id })}
    >
      <strong className={styles.title}>{card.title}</strong>
      <span className={styles.meta}>
        {card.owner}
        <Badge priority={card.priority} />
      </span>
    </button>
  );
});
