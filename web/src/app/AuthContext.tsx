import React, { createContext, useContext } from 'react';
import { useQuery } from '@tanstack/react-query';
import { api } from '../api/client';
import type { AuthMeResponse, Role } from '../api/types';

interface AuthCtx {
  user: AuthMeResponse | null;
  loading: boolean;
  isReviewer: boolean;
  isAdmin: boolean;
  roleLabel: string;
}

const ROLE_LABELS: Record<Role, string> = {
  reader: 'Lecteur',
  reviewer: 'Réviseur',
  admin: 'Admin',
};

const AuthContext = createContext<AuthCtx>({
  user: null,
  loading: true,
  isReviewer: false,
  isAdmin: false,
  roleLabel: 'Lecteur',
});

export function AuthProvider({ children }: { children: React.ReactNode }) {
  const { data, isLoading } = useQuery({
    queryKey: ['auth-me'],
    queryFn: ({ signal }) => api.authMe(signal),
    staleTime: 5 * 60 * 1000,
    retry: 1,
  });

  const role: Role = data?.role ?? 'reader';
  const isAdmin = role === 'admin';
  const isReviewer = role === 'reviewer' || isAdmin;

  return (
    <AuthContext.Provider
      value={{
        user: data ?? null,
        loading: isLoading,
        isReviewer,
        isAdmin,
        roleLabel: ROLE_LABELS[role],
      }}
    >
      {children}
    </AuthContext.Provider>
  );
}

export function useAuth() {
  return useContext(AuthContext);
}
