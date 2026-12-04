import { LitElement, html } from 'lit';

// The members' area of the landing page; it renders into the light DOM so the global stylesheet
// applies. The login takes its place once members can sign in.
export class UhmaApp extends LitElement {
  createRenderRoot(): this {
    return this;
  }

  render() {
    return html`
      <h2>Members</h2>
      <p>The members' area opens soon: our events, their challenges and the scores, for everyone who was there.</p>
    `;
  }
}

customElements.define('uhma-app', UhmaApp);
