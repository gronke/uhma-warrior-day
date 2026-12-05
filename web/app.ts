import { LitElement, html } from 'lit';

interface Member {
  username: string;
  name: string;
}

// The members' area of the landing page: zutritt's login view for visitors, and for a member
// whose session is open, the way on and out. It renders into the light DOM so the global
// stylesheet applies.
export class UhmaApp extends LitElement {
  static properties = {
    member: { state: true },
    checked: { state: true },
  };

  declare member: Member | null;
  declare checked: boolean;

  constructor() {
    super();
    this.member = null;
    this.checked = false;
  }

  createRenderRoot(): this {
    return this;
  }

  connectedCallback() {
    super.connectedCallback();
    this.check();
  }

  // Asks whom the session belongs to; without one the answer is a refusal.
  async check() {
    try {
      const reply = await fetch('/api/me', { credentials: 'same-origin' });
      this.member = reply.ok ? await reply.json() : null;
    } catch {
      this.member = null;
    }
    this.checked = true;
  }

  render() {
    if (!this.checked) {
      return html`<h2>Members</h2>`;
    }
    if (this.member) {
      return html`
        <h2>Members</h2>
        <p>You are logged in as ${this.member.name}.</p>
        <p><a href="/welcome">Continue to the members' pages</a></p>
        <uhma-logout></uhma-logout>
      `;
    }
    return html`
      <h2>Members</h2>
      <p>Sign in with your username and password; an organizer's invite gives you a first one.</p>
      <sys-auth-local-login></sys-auth-local-login>
    `;
  }
}

customElements.define('uhma-app', UhmaApp);

// Navigation around zutritt's views: a login leads to the welcome page, and a completed
// set-password action reloads it, which then shows the member's links.
document.addEventListener('auth-success', () => location.assign('/welcome'));
document.addEventListener('action-complete', () => location.reload());

// Ends the session through zutritt's logout, which spans every provider.
export class UhmaLogout extends LitElement {
  createRenderRoot(): this {
    return this;
  }

  render() {
    return html`<button @click=${this.logout}>Log out</button>`;
  }

  async logout() {
    await fetch('/auth/logout', { method: 'POST', credentials: 'same-origin' });
    location.assign('/');
  }
}

customElements.define('uhma-logout', UhmaLogout);

// The organizers' invite: creates the member, then asks the password provider for a one-time
// temporary password, shown once for handing over in person or by message. A new member joins
// the page's members table as invited.
export class UhmaInvite extends LitElement {
  static properties = {
    csrfToken: { type: String, attribute: 'csrf-token' },
    message: { state: true },
    temporary: { state: true },
    busy: { state: true },
  };

  declare csrfToken: string;
  declare message: string;
  declare temporary: string;
  declare busy: boolean;

  constructor() {
    super();
    this.csrfToken = '';
    this.message = '';
    this.temporary = '';
    this.busy = false;
  }

  createRenderRoot(): this {
    return this;
  }

  render() {
    return html`
      <form @submit=${this.invite}>
        <label>Username <input name="username" required autocomplete="off"></label>
        <label>Name <input name="name" required autocomplete="off"></label>
        <label><input type="checkbox" name="organizer"> Organizer</label>
        <button ?disabled=${this.busy}>Invite</button>
      </form>
      ${this.message ? html`<p role="status">${this.message}</p>` : ''}
      ${this.temporary
        ? html`<p>Temporary password, shown once: <code>${this.temporary}</code></p>`
        : ''}
    `;
  }

  async invite(event: SubmitEvent) {
    event.preventDefault();
    const form = event.target as HTMLFormElement;
    const data = new FormData(form);
    const username = String(data.get('username') ?? '').trim().toLowerCase();
    const name = String(data.get('name') ?? '').trim();
    const organizer = data.get('organizer') === 'on';
    const headers = { 'content-type': 'application/json', 'x-csrf-token': this.csrfToken };
    this.busy = true;
    this.message = '';
    this.temporary = '';
    try {
      const created = await fetch('/admin/members', {
        method: 'POST',
        credentials: 'same-origin',
        headers,
        body: JSON.stringify({ username, display_name: name, organizer }),
      });
      if (!created.ok && created.status !== 409) {
        this.message = `The member could not be created: ${await created.text()}`;
        return;
      }
      const invited = await fetch(`/api/local/invite/${encodeURIComponent(username)}`, {
        method: 'POST',
        credentials: 'same-origin',
        headers,
      });
      if (invited.status === 409) {
        this.message = `${username} has set a password already.`;
        return;
      }
      if (!invited.ok) {
        this.message = `The invite failed (${invited.status}).`;
        return;
      }
      const { temporary_password } = await invited.json();
      this.temporary = temporary_password;
      this.message = `Invited ${username}: they log in with the temporary password once and choose their own.`;
      if (created.ok) {
        listMember(username, name, organizer);
      }
      form.reset();
    } finally {
      this.busy = false;
    }
  }
}

// Adds a row to the members table of the organizers' page, built from nodes so no name reaches
// the markup.
function listMember(username: string, name: string, organizer: boolean) {
  const table = document.getElementById('members') as HTMLTableElement | null;
  if (!table) {
    return;
  }
  const row = table.insertRow();
  const code = document.createElement('code');
  code.textContent = username;
  row.insertCell().textContent = name;
  row.insertCell().append(code);
  row.insertCell().textContent = organizer ? 'organizer' : 'member';
  row.insertCell().textContent = 'approved';
  row.insertCell().textContent = 'invited';
}

customElements.define('uhma-invite', UhmaInvite);
