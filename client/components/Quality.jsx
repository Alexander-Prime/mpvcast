import { send } from "../api.js";
import "./Quality.css";

const HEIGHTS = [1080, 720, 480, 360];
const CUSTOM = "";

export const Quality = ({ maxHeight }) => (
  <label class="Quality" title="Applies to the next item loaded">
    Quality
    <select
      value={HEIGHTS.includes(maxHeight) ? String(maxHeight) : CUSTOM}
      onChange={(event) =>
        send("PATCH", "/status", { max_height: Number(event.target.value) })
      }
    >
      <option value={CUSTOM} hidden>
        Custom
      </option>
      {HEIGHTS.map((height) => (
        <option value={height}>{height}p</option>
      ))}
    </select>
  </label>
);
