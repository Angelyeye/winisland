import ReactMarkdown from 'react-markdown';
import rehypeSanitize from 'rehype-sanitize';
import remarkGfm from 'remark-gfm';

/**
 * Safe Markdown renderer for completion summaries and plan bodies.
 * Raw HTML is never rendered (react-markdown default), and the tree is
 * additionally sanitised. Links never navigate the WebView.
 */
export function Markdown({ children }: { children: string }) {
  return (
    <div className="md">
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        rehypePlugins={[rehypeSanitize]}
        components={{
          a: ({ href, children: linkChildren }) => (
            <a
              href={href}
              title={href}
              onClick={(event) => event.preventDefault()}
            >
              {linkChildren}
            </a>
          ),
        }}
      >
        {children}
      </ReactMarkdown>
    </div>
  );
}
