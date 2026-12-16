import { classes } from "../classes.js";
import { send } from "../api.js";
import "./Queue.css";

export const Queue = ({ tracks, currentIndex }) => (
  <section class="Queue">
    <h2>Queue</h2>
    <ol class="Queue-list">
      {tracks.map((track, index) => (
        <li class={classes("Queue-list-item", index === currentIndex && "is-current")}>
          <button
            class="Queue-list-item-playButton"
            onClick={() => send("PUT", "/playback/current_index", { index })}
          >
            {track.title ?? track.url}
          </button>
        </li>
      ))}
    </ol>
    <button onClick={() => send("DELETE", "/queue")}>Clear queue</button>
  </section>
);
