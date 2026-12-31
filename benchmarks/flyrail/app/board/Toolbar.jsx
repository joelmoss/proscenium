import styles from "./Toolbar.module.css";
import { priorities } from "./data.js";
import { useBoard, useDispatch } from "./store.jsx";

export default function Toolbar({ visibleCount }) {
  const { cards, query, priority, compact } = useBoard();
  const dispatch = useDispatch();

  return (
    <header className={styles.toolbar}>
      <h1>Product board</h1>
      <input
        className={styles.field}
        type="search"
        aria-label="Search tasks"
        placeholder="Title, owner or tag"
        value={query}
        onChange={(event) => dispatch({ type: "search", query: event.target.value })}
      />
      <select
        className={styles.field}
        aria-label="Priority"
        value={priority}
        onChange={(event) => dispatch({ type: "filter", priority: event.target.value })}
      >
        <option value="all">All priorities</option>
        {priorities.map((name) => (
          <option key={name}>{name}</option>
        ))}
      </select>
      <label>
        <input
          type="checkbox"
          checked={compact}
          onChange={() => dispatch({ type: "toggleCompact" })}
        />{" "}
        Compact
      </label>
      <p role="status">
        {visibleCount} of {cards.length} tasks
      </p>
    </header>
  );
}
