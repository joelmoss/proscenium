import Card from "./Card.jsx";
import styles from "./Column.module.css";

export default function Column({ name, cards }) {
  return (
    <section className={styles.column} aria-label={name}>
      <h2>
        {name} <span className={styles.count}>{cards.length}</span>
      </h2>
      <ul className={styles.list}>
        {cards.map((card) => (
          <li key={card.id}>
            <Card card={card} />
          </li>
        ))}
      </ul>
    </section>
  );
}
