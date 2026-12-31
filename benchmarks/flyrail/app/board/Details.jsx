import { useEffect, useRef } from "react";
import Badge from "./Badge.jsx";
import styles from "./Details.module.css";
import { statuses } from "./data.js";
import { useDispatch } from "./store.jsx";

export default function Details({ card }) {
  const dispatch = useDispatch();
  const heading = useRef(null);

  useEffect(() => heading.current.focus(), [card.id]);

  return (
    <aside className={styles.details} aria-label="Task details">
      <p className={styles.id}>{card.id}</p>
      <h2 ref={heading} tabIndex={-1}>
        {card.title}
      </h2>
      <p>{card.summary}</p>
      <dl className={styles.facts}>
        <dt>Owner</dt>
        <dd>{card.owner}</dd>
        <dt>Tag</dt>
        <dd>{card.tag}</dd>
        <dt>Priority</dt>
        <dd>
          <Badge priority={card.priority} />
        </dd>
      </dl>
      <label>
        Status{" "}
        <select
          className={styles.control}
          value={card.status}
          onChange={(event) =>
            dispatch({ type: "move", id: card.id, status: event.target.value })
          }
        >
          {statuses.map((status) => (
            <option key={status.id} value={status.id}>
              {status.name}
            </option>
          ))}
        </select>
      </label>
      <button
        type="button"
        className={styles.control}
        onClick={() => dispatch({ type: "select", id: null })}
      >
        Close
      </button>
    </aside>
  );
}
