import React, { createContext, useContext, useState } from 'react';

export interface ActiveDossierRef {
  dossier_id: string;
  title: string;
  facts_date: string | null;
}

export interface RecentDocRef {
  corpus: string;
  source_id: string;
  title: string;
}

interface WorkspaceCtx {
  factsDate: string;
  setFactsDate: (d: string) => void;
  activeDossier: ActiveDossierRef | null;
  setActiveDossier: (d: ActiveDossierRef | null) => void;
  recentDocs: RecentDocRef[];
  pushRecentDoc: (doc: RecentDocRef) => void;
  commandOpen: boolean;
  setCommandOpen: (open: boolean) => void;
  toast: { message: string; tone: 'ok' | 'warn' | 'danger' } | null;
  notify: (message: string, tone?: 'ok' | 'warn' | 'danger') => void;
}

const WorkspaceContext = createContext<WorkspaceCtx | null>(null);

export function WorkspaceProvider({ children }: { children: React.ReactNode }) {
  const [factsDate, setFactsDate] = useState<string>('');
  const [activeDossier, setActiveDossier] = useState<ActiveDossierRef | null>(null);
  const [recentDocs, setRecentDocs] = useState<RecentDocRef[]>([]);
  const [commandOpen, setCommandOpen] = useState(false);
  const [toast, setToast] = useState<WorkspaceCtx['toast']>(null);

  const pushRecentDoc = (doc: RecentDocRef) => {
    setRecentDocs((prev) => {
      const next = [doc, ...prev.filter((d) => !(d.corpus === doc.corpus && d.source_id === doc.source_id))];
      return next.slice(0, 8);
    });
  };

  const notify = (message: string, tone: 'ok' | 'warn' | 'danger' = 'ok') => {
    setToast({ message, tone });
    window.setTimeout(() => {
      setToast((cur) => (cur?.message === message ? null : cur));
    }, 3200);
  };

  return (
    <WorkspaceContext.Provider
      value={{
        factsDate,
        setFactsDate,
        activeDossier,
        setActiveDossier,
        recentDocs,
        pushRecentDoc,
        commandOpen,
        setCommandOpen,
        toast,
        notify,
      }}
    >
      {children}
    </WorkspaceContext.Provider>
  );
}

export function useWorkspace() {
  const ctx = useContext(WorkspaceContext);
  if (!ctx) throw new Error('useWorkspace must be used inside WorkspaceProvider');
  return ctx;
}
