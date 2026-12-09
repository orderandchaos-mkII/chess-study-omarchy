<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 512 512">
  <title>Chess Study</title>
  <desc>A framed two-by-two chessboard tile with a crisp Staunton knight piece centered on top, following the active Omarchy theme palette.</desc>
  <defs>
    <linearGradient id="board-dark" x1="0" y1="0" x2="1" y2="1">
      <stop stop-color="{{ icon_main }}"/>
      <stop offset="1" stop-color="{{ icon_main_end }}"/>
    </linearGradient>
    <clipPath id="board-inner">
      <rect x="96" y="96" width="320" height="320" rx="34"/>
    </clipPath>
  </defs>
  <!-- Board tile hard shadow and outer frame, matching Omarchy papercraft apps. -->
  <rect x="68" y="68" width="376" height="376" rx="56" fill="{{ icon_shadow }}" transform="translate(0 12)"/>
  <rect x="68" y="68" width="376" height="376" rx="56" fill="{{ icon_body }}" stroke="{{ icon_edge }}" stroke-width="4"/>
  <!-- 2x2 chessboard squares -->
  <g clip-path="url(#board-inner)">
    <rect x="96" y="96" width="160" height="160" fill="{{ icon_paper }}"/>
    <rect x="256" y="256" width="160" height="160" fill="{{ icon_paper }}"/>
    <rect x="256" y="96" width="160" height="160" fill="url(#board-dark)"/>
    <rect x="96" y="256" width="160" height="160" fill="url(#board-dark)"/>
  </g>
  <!-- Crisp Chessnut Knight silhouette (Apache-2.0) centered over the board -->
  <g transform="translate(66 64) scale(0.475)">
    <!-- Drop shadow -->
    <g transform="translate(0 24)" opacity="0.55">
      <path fill="{{ icon_shadow }}" stroke="{{ icon_shadow }}" stroke-width="34" stroke-linejoin="round" stroke-linecap="round"
            d="M320 186c-12.4-17.9-9.8-49.7 7-75.1a68.2 68.2 0 0 1 35.2 70.6"/>
      <path fill="{{ icon_shadow }}" stroke="{{ icon_shadow }}" stroke-width="34" stroke-linejoin="round" stroke-linecap="round"
            d="M645.3 692.2V280.6C588 238.8 503 194.8 448.7 182.5c-42.6-9.7-101.3-2.1-148.6 13.2a96 96 0 0 0-81.5-60.4c6.3 29.6 5.9 74.3 24.3 97.7-7 16.2-32.1 69.4-48.7 119.3v39.4a5617.5 5617.5 0 0 0-43.4 212.8L271.7 656l22.4-58.1c15.2-22.7 45.7-60.9 65-78.2 24.5-10.3 55.9-29.4 66.7-59.2 14-38.4 6.3-84.3-10.5-119.9 31 30.2 50 77 50 127.8 0 68.1-38.1 145.9-104.7 223.7h284.7z"/>
    </g>
    <!-- Back ear -->
    <path fill="{{ icon_mark }}" stroke="{{ icon_contrast }}" stroke-width="30" stroke-linejoin="round" stroke-linecap="round"
          d="M320 186c-12.4-17.9-9.8-49.7 7-75.1a68.2 68.2 0 0 1 35.2 70.6"/>
    <!-- Main knight head, neck, and base -->
    <path fill="{{ icon_mark }}" stroke="{{ icon_contrast }}" stroke-width="30" stroke-linejoin="round" stroke-linecap="round"
          d="M645.3 692.2V280.6C588 238.8 503 194.8 448.7 182.5c-42.6-9.7-101.3-2.1-148.6 13.2a96 96 0 0 0-81.5-60.4c6.3 29.6 5.9 74.3 24.3 97.7-7 16.2-32.1 69.4-48.7 119.3v39.4a5617.5 5617.5 0 0 0-43.4 212.8L271.7 656l22.4-58.1c15.2-22.7 45.7-60.9 65-78.2 24.5-10.3 55.9-29.4 66.7-59.2 14-38.4 6.3-84.3-10.5-119.9 31 30.2 50 77 50 127.8 0 68.1-38.1 145.9-104.7 223.7h284.7z"/>
    <!-- Nostril and eye -->
    <path fill="{{ icon_contrast }}" d="M179.8 574.8c19.4-10.9 33.9 3.8 22.4 25.2z"/>
    <path fill="{{ icon_contrast }}" d="M231.5 357.9c-7 9.5-.6 29.3 6 34.5a50 50 0 0 0 18.6-8l21.5-24.9-4.5-3.7a264 264 0 0 0-41.6 2.1z"/>
  </g>
</svg>
