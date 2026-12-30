import { Navigate, Route, Routes } from 'react-router-dom';
import { Shell } from './Shell';
import { HomePage } from '../features/search/HomePage';
import { SearchPage } from '../features/search/SearchPage';
import { ReaderPage } from '../features/reader/ReaderPage';
import { EvidencePage } from '../features/evidence/EvidencePage';
import { GraphPage } from '../features/graph/GraphPage';
import { DossiersPage } from '../features/dossiers/DossiersPage';
import { VeillePage } from '../features/veille/VeillePage';
import { NotesPage } from '../features/dossiers/NotesPage';
import { CitationAuditPage } from '../features/tools/CitationAuditPage';
import { OpposabilityPage } from '../features/tools/OpposabilityPage';
import { CalculatorsPage } from '../features/tools/CalculatorsPage';
import { TemplatesPage } from '../features/tools/TemplatesPage';
import { ReviewQueuePage } from '../features/admin/ReviewQueuePage';
import { DecisionsPage } from '../features/admin/DecisionsPage';
import { SearchDebugPage } from '../features/admin/SearchDebugPage';
import { CorpusHealthPage } from '../features/admin/CorpusHealthPage';

export function App() {
  return (
    <Shell>
      <Routes>
        <Route path="/" element={<HomePage />} />
        <Route path="/search" element={<SearchPage />} />
        <Route path="/doc/:corpus/:sourceId" element={<ReaderPage />} />
        <Route path="/evidence" element={<EvidencePage />} />
        <Route path="/graph" element={<GraphPage />} />
        <Route path="/dossiers" element={<DossiersPage />} />
        <Route path="/dossiers/:dossierId" element={<DossiersPage />} />
        <Route path="/veille" element={<VeillePage />} />
        <Route path="/notes" element={<NotesPage />} />
        <Route path="/tools/audit" element={<CitationAuditPage />} />
        <Route path="/tools/opposability" element={<OpposabilityPage />} />
        <Route path="/tools/calculators" element={<CalculatorsPage />} />
        <Route path="/tools/templates" element={<TemplatesPage />} />
        <Route path="/admin/reviews" element={<ReviewQueuePage />} />
        <Route path="/admin/decisions" element={<DecisionsPage />} />
        <Route path="/admin/debug" element={<SearchDebugPage />} />
        <Route path="/admin/corpus" element={<CorpusHealthPage />} />
        <Route path="*" element={<Navigate to="/" replace />} />
      </Routes>
    </Shell>
  );
}
