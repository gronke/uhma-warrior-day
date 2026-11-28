import { LitElement, html } from 'lit';

// The application shell; it renders into the light DOM so the global stylesheet applies.
export class UhmaApp extends LitElement {
  createRenderRoot(): this {
    return this;
  }

  render() {
    return html`
      <h1>UHMA: Warrior Day</h1>
      <p>Good vibes only.</p>
    `;
  }
}

customElements.define('uhma-app', UhmaApp);
