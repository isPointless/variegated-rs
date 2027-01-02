import { ComponentChildren } from 'preact';
import { useState } from 'preact/hooks';
import { tokens } from '@variegated-coffee/ui';

/**
 * A field with an (i) beside its label that opens a plain explanation underneath it.
 *
 * Opened by a press rather than on hover: the page is used from a phone next to the machine
 * as often as from a laptop, and a phone has no hover.
 */
export function WithInfo({
  info,
  children,
}: {
  /** What the field does, and what turning it up or down changes. */
  info: ComponentChildren;
  children: ComponentChildren;
}) {
  const [open, setOpen] = useState(false);
  return (
    <div style={{ position: 'relative' }}>
      <button
        type="button"
        aria-label={open ? 'Hide explanation' : 'Explain this setting'}
        aria-expanded={open}
        onClick={() => setOpen(!open)}
        style={{
          position: 'absolute',
          top: 0,
          right: 0,
          width: '1.3rem',
          height: '1.3rem',
          padding: 0,
          borderRadius: '50%',
          border: `1px solid ${tokens.color.info}`,
          background: open ? tokens.color.info : 'transparent',
          color: open ? tokens.color.onFill : tokens.color.info,
          font: 'italic 600 0.8rem/1 Georgia, serif',
          cursor: 'pointer',
        }}
      >
        i
      </button>
      {children}
      {open && (
        <div
          style={{
            marginTop: tokens.space.xs,
            padding: tokens.space.sm,
            borderRadius: tokens.radius.sm,
            border: `1px solid ${tokens.color.infoBorder}`,
            backgroundColor: tokens.color.infoSurface,
            color: tokens.color.infoInk,
            fontSize: '0.85rem',
            lineHeight: 1.4,
          }}
        >
          {info}
        </div>
      )}
    </div>
  );
}
