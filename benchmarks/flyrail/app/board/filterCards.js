import { matchSorter, rankings } from "match-sorter";

const options = { keys: ["title", "owner", "tag"], threshold: rankings.CONTAINS };

export default function filterCards(cards, query, priority) {
  const candidates =
    priority === "all" ? cards : cards.filter((card) => card.priority === priority);
  const term = query.trim();

  // match-sorter sorts even when the term is empty, which would lose the board's own order.
  return term ? matchSorter(candidates, term, options) : candidates;
}
