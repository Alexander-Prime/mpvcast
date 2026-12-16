import { Icon } from "./Icon.jsx";
import "./TransportButton.css";

export const TransportButton = ({
  class: className,
  label,
  title = label,
  icon,
  onClick,
}) => (
  <button class={className} title={title} aria-label={label} onClick={onClick}>
    <Icon class="TransportButton-icon" name={icon} />
  </button>
);
