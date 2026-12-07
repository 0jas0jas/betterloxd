import React from "react";
import ReactDOM from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createHashRouter, RouterProvider } from "react-router";

import Layout from "./Layout";
import Home from "./pages/Home";
import Import from "./pages/Import";
import FixMatches from "./pages/FixMatches";
import Library from "./pages/Library";
import Settings from "./pages/Settings";
import Taste from "./pages/Taste";
import ForYou from "./pages/ForYou";
import Tonight from "./pages/Tonight";
import Film from "./pages/Film";
import "./global.css";

const queryClient = new QueryClient({
  defaultOptions: { queries: { retry: false, refetchOnWindowFocus: false } },
});

// Hash routing: the bundled app is served as static files, so there's no server to
// rewrite deep links back to index.html.
const router = createHashRouter([
  {
    element: <Layout />,
    children: [
      { index: true, element: <Home /> },
      { path: "for-you", element: <ForYou /> },
      { path: "tonight", element: <Tonight /> },
      { path: "film/:tmdbId", element: <Film /> },
      { path: "taste", element: <Taste /> },
      { path: "library", element: <Library /> },
      { path: "import", element: <Import /> },
      { path: "fix-matches", element: <FixMatches /> },
      { path: "settings", element: <Settings /> },
    ],
  },
]);

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>
  </React.StrictMode>,
);
