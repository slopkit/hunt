const out = document.getElementById("out");

function look() {
  out.textContent = "A lamp";
}

// Runs right before the page is gone.
function buy() {
  rememberOrder();
  location.href = "/site/thanks.html";
}

function rememberOrder() {
  sessionStorage.order = "lamp";
}

async function greet() {
  out.textContent = await (await fetch("/greeting")).text();
}

export function neverRuns() {
  return 0;
}

document.getElementById("look").addEventListener("click", look);
document.getElementById("buy").addEventListener("click", buy);
document.getElementById("greet").addEventListener("click", greet);
