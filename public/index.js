// Powered by Quotable
// https://github.com/lukePeavey/quotable

const quote = document.querySelector("blockquote");
const author = document.querySelector("figcaption");

async function updateQuote() {
  try {
    const response = await fetch("/random?count=1");
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    const [{ content, author: name }] = await response.json();
    // The API wraps the text in quotation marks.
    quote.textContent = content.slice(1, -1);
    author.textContent = name;
  } catch (error) {
    console.error(error);
    quote.textContent = "The quote could not be loaded. Check your connection and try again.";
    author.textContent = "";
  }
}

document.querySelector("button").addEventListener("click", updateQuote);
updateQuote();
