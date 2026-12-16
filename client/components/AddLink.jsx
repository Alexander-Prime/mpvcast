import { useRef } from "preact/hooks";
import { send } from "../api.js";
import "./AddLink.css";

export const AddLink = () => {
  const dialog = useRef();
  const form = useRef();
  const playNow = useRef();

  const submit = async (event) => {
    event.preventDefault();
    await send("POST", "/queue", {
      url: event.target.url.value,
      play_now: event.submitter === playNow.current,
    });
    dialog.current.close();
  };

  return (
    <div class="AddLink">
      <button onClick={() => dialog.current.showModal()}>Add link</button>
      <dialog
        class="AddLink-dialog"
        ref={dialog}
        onClose={() => form.current.reset()}
      >
        <form class="AddLink-dialog-form" ref={form} onSubmit={submit}>
          <input
            type="url"
            name="url"
            placeholder="Paste a link"
            aria-label="Link"
            required
            autofocus
          />
          <div class="AddLink-dialog-form-actions">
            <button class="AddLink-dialog-form-actions-button">Add to queue</button>
            <button class="AddLink-dialog-form-actions-button" ref={playNow}>
              Play now
            </button>
            <button
              class="AddLink-dialog-form-actions-button"
              type="button"
              onClick={() => dialog.current.close()}
            >
              Cancel
            </button>
          </div>
        </form>
      </dialog>
    </div>
  );
};
