// What the explorer page does: asks each seed for its newest block and
// which network it is on, and fills in the table and the notice above it.
// It is a file of its own so that the page can forbid scripts written into
// it (Lockpick findings LP-4SJ838 and LP-WFHY62).
(function () {
  var DOMAIN = "covenantstandard.online";
  var SEEDS = [
    ["Singapore", "singapore"],
    ["Atlanta", "atlanta"],
    ["Los Angeles", "losangeles"],
    ["Toronto", "toronto"],
    ["Amsterdam", "amsterdam"],
    ["Mumbai", "mumbai"]
  ];
  // What the page says of a network, by the name a seed gives it. The page
  // names the network the seeds say they are on and never one of its own:
  // which chain a seed's address shows is settled on the seed.
  var NETWORKS = {
    devnet: {
      called: "the development network",
      note: "Its coins have no value, and it may be wiped at any time. The CVN Testnet starts from Bitcoin block 982,000."
    },
    cvn_testnet: {
      called: "the CVN Testnet",
      note: "The public test of the launch rules, started from Bitcoin block 982,000. Its coins have no value and carry over to nothing."
    }
  };
  // The network the seeds are moving to, where they are not all on one.
  var NEWEST_NETWORK = "cvn_testnet";

  var body = document.getElementById("seeds");
  var summary = document.getElementById("summary");
  var shown = document.getElementById("network-shown");
  var rows = SEEDS.map(function (seed) {
    var url = "https://" + seed[1] + "." + DOMAIN + "/";
    var row = document.createElement("tr");
    function cell(text, className) {
      var td = document.createElement("td");
      td.textContent = text;
      if (className) td.className = className;
      row.appendChild(td);
      return td;
    }
    cell(seed[0]);
    var height = cell("…", "mono");
    var block = cell("…", "mono");
    var races = cell("…", "mono");
    var last = document.createElement("td");
    var link = document.createElement("a");
    link.href = url;
    link.textContent = "Open explorer";
    last.appendChild(link);
    row.appendChild(last);
    body.appendChild(row);
    return { url: url, height: height, block: block, races: races, answer: null, network: null };
  });

  function asked(url) {
    var stop = new AbortController();
    var timer = setTimeout(function () { stop.abort(); }, 8000);
    return fetch(url, { signal: stop.signal, cache: "no-store" })
      .then(function (reply) { return reply.json(); })
      .then(
        function (data) { clearTimeout(timer); return data; },
        function (fault) { clearTimeout(timer); throw fault; }
      );
  }

  function ask(row) {
    return asked(row.url + "block")
      .then(function (data) {
        if (typeof data.current_height !== "number" || typeof data.block_hash !== "string") throw new Error("unexpected reply");
        row.answer = { height: data.current_height, hash: data.block_hash };
        row.height.textContent = data.current_height.toLocaleString("en");
        row.height.className = "mono";
        row.block.textContent = data.block_hash.slice(0, 16) + "…";
        row.block.title = data.block_hash;
        row.races.textContent = typeof data.races === "number" ? String(data.races) : "–";
      })
      .catch(function () {
        row.answer = null;
        row.height.textContent = "no answer";
        row.height.className = "bad";
        row.block.textContent = "–";
        row.races.textContent = "–";
      });
  }

  // Which network a seed says it is on. A name of any other form than a
  // network's is taken for no answer: it ends up on the page.
  function askNetwork(row) {
    return asked(row.url + "network")
      .then(function (data) {
        var name = data.network;
        row.network = typeof name === "string" && /^[a-z0-9_]{1,32}$/.test(name) ? name : null;
      })
      .catch(function () { row.network = null; });
  }

  function calledOf(name) {
    return NETWORKS[name] ? NETWORKS[name].called : "the network " + name;
  }

  // The names the seeds gave, each once, the network they are moving to
  // first.
  function networksSaid() {
    var names = [];
    rows.forEach(function (row) {
      if (row.network && names.indexOf(row.network) < 0) names.push(row.network);
    });
    names.sort(function (a, b) {
      return (b === NEWEST_NETWORK) - (a === NEWEST_NETWORK) || (a < b ? -1 : 1);
    });
    return names;
  }

  function showNetwork() {
    var names = networksSaid();
    function say(strong, name, rest) {
      shown.textContent = "";
      var b = document.createElement("b");
      b.textContent = strong;
      shown.appendChild(b);
      if (name) {
        shown.appendChild(document.createTextNode(" ("));
        var code = document.createElement("code");
        code.textContent = name;
        shown.appendChild(code);
        shown.appendChild(document.createTextNode(")"));
      }
      shown.appendChild(document.createTextNode(rest));
    }
    if (names.length === 0) {
      say("Network shown:", "", " no seed has said which network it is on just now.");
      return;
    }
    if (names.length === 1) {
      var known = NETWORKS[names[0]];
      say("Network shown: " + calledOf(names[0]), names[0], ". " + (known ? known.note : "Its coins have no value."));
      return;
    }
    var parts = names.map(function (name) {
      var count = rows.filter(function (row) { return row.network === name; }).length;
      return count + " on " + calledOf(name) + " (" + name + ")";
    });
    say("The seeds are not all on one network just now:", "", " " + parts.join(", ") + ". This is what a change of network looks like while it is under way, and it settles when every seed has started on the new one.");
  }

  function report() {
    var answered = rows.filter(function (row) { return row.answer; });
    if (answered.length === 0) {
      summary.textContent = "None of the seeds answered just now. They may be restarting, or your connection may be blocking them.";
      summary.className = "bad";
      return;
    }
    var text = answered.length + " of " + rows.length + " seeds answered. ";
    // Seeds on different networks hold different chains, and their heights
    // say nothing of each other: the seeds on the network being moved to
    // are held to one another, and the rest are counted.
    var names = networksSaid();
    var compared = answered;
    if (names.length > 1) {
      compared = answered.filter(function (row) { return row.network === names[0]; });
      text += compared.length + " of them on " + calledOf(names[0]) + ": ";
      if (compared.length === 0) {
        summary.textContent = text + "none answered with a block.";
        summary.className = "quiet";
        return;
      }
    }
    var top = Math.max.apply(null, compared.map(function (row) { return row.answer.height; }));
    var atTop = compared.filter(function (row) { return row.answer.height === top; });
    var sameBlock = atTop.every(function (row) { return row.answer.hash === atTop[0].answer.hash; });
    var farBehind = compared.filter(function (row) { return top - row.answer.height > 2; }).length;
    if (!sameBlock) {
      text += "Seeds at height " + top.toLocaleString("en") + " show different blocks: two blocks are competing, which settles with the next block.";
      summary.className = "quiet";
    } else if (farBehind > 0) {
      text += farBehind + (farBehind === 1 ? " is" : " are") + " more than two blocks behind the others.";
      summary.className = "bad";
    } else {
      text += (compared.length === 1 ? "It is" : "They agree,") + " at height " + top.toLocaleString("en") + ".";
      summary.className = names.length > 1 ? "quiet" : "good";
    }
    summary.textContent = text;
  }

  function round() {
    Promise.all(rows.map(function (row) {
      return Promise.all([ask(row), askNetwork(row)]);
    })).then(function () {
      showNetwork();
      report();
    });
  }
  round();
  setInterval(round, 30000);
})();
