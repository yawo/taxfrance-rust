import { useParams } from 'react-router-dom';
import { DocumentReaderPanel } from './DocumentReaderPanel';

export function ReaderPage() {
  const { corpus = 'legi', sourceId = '' } = useParams();
  return <DocumentReaderPanel corpus={corpus} sourceId={decodeURIComponent(sourceId)} />;
}
