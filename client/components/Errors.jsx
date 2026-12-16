import "./Errors.css";

export const Errors = ({ errors }) =>
  errors.length > 0 && (
    <div class="Errors">
      {errors.map((error) => (
        <p>{error.message}</p>
      ))}
    </div>
  );
