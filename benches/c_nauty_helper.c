#include <nauty.h>

/*
 * Thin wrapper around densenauty for benchmarking against canonaut.
 *
 * g      : input graph  (n*m setwords, MSB-0 adjacency bit-matrix)
 * lab    : pre-allocated int[n]   (filled by nauty: canonical labeling)
 * ptn    : pre-allocated int[n]   (re-initialised by nauty: defaultptn=TRUE)
 * orbits : pre-allocated int[n]   (filled by nauty: orbit indices)
 * canong : pre-allocated graph[n*m] (canonical graph output)
 * m      : setwords per row  (= ceil(n/WORDSIZE))
 * n      : number of vertices
 */
void c_nauty_dense_canonize(
    graph *g,
    int *lab, int *ptn, int *orbits,
    graph *canong,
    int m, int n
) {
    DEFAULTOPTIONS_GRAPH(opts);
    opts.getcanon = TRUE;
    statsblk stats;
    densenauty(g, lab, ptn, orbits, &opts, &stats, m, n, canong);
}

/*
 * Same call, but also reporting nauty's search statistics, so the port's
 * search tree can be compared against the reference's node for node.
 */
void c_nauty_dense_canonize_stats(
    graph *g,
    int *lab, int *ptn, int *orbits,
    graph *canong,
    int m, int n,
    double *group_size1, int *group_size2, int *num_orbits, int *num_generators,
    long *num_nodes, long *num_bad_leaves, int *max_level, long *canon_updates
) {
    DEFAULTOPTIONS_GRAPH(opts);
    opts.getcanon = TRUE;
    statsblk stats;
    densenauty(g, lab, ptn, orbits, &opts, &stats, m, n, canong);

    *group_size1 = stats.grpsize1;
    *group_size2 = stats.grpsize2;
    *num_orbits = stats.numorbits;
    *num_generators = stats.numgenerators;
    *num_nodes = stats.numnodes;
    *num_bad_leaves = stats.numbadleaves;
    *max_level = stats.maxlevel;
    *canon_updates = stats.canupdates;
}

/* Correctness oracle for colored graphs and digraphs. lab/ptn are initialized
 * by the caller when colored is true. Keep this independent of Rust's setup. */
void c_nauty_reference(
    graph *g, int *lab, int *ptn, int *orbits, graph *canong,
    int m, int n, int directed, int colored,
    double *group_size1, int *group_size2
) {
    DEFAULTOPTIONS_GRAPH(opts);
    opts.getcanon = TRUE;
    opts.digraph = directed;
    opts.defaultptn = !colored;
    if (directed) opts.tc_level = 0;
    statsblk stats;
    densenauty(g, lab, ptn, orbits, &opts, &stats, m, n, canong);
    *group_size1 = stats.grpsize1;
    *group_size2 = stats.grpsize2;
}

#include <nausparse.h>

/* Sparse oracle: input is dense only at the test boundary. Canonical output
 * is converted back to a matrix for comparison, never compared to dense nauty's
 * (potentially different) representative. No C dependency in normal builds. */
void c_nauty_sparse_reference(
    graph *g, int *lab, int *ptn, int *orbits, graph *canong,
    int m, int n, int directed, int colored,
    double *group_size1, int *group_size2
) {
    DEFAULTOPTIONS_SPARSEGRAPH(opts);
    SG_DECL(sg);
    SG_DECL(canon);
    statsblk stats;
    opts.getcanon = TRUE;
    opts.digraph = directed;
    opts.defaultptn = !colored;
    /* Loops need digraph mode but, as in labelg -S, no invariant. */
    for (int v = 0; v < n && !opts.digraph; ++v)
        if (ISELEMENT(GRAPHROW(g, v, m), v)) opts.digraph = TRUE;
    if (directed) {
        opts.invarproc = adjacencies_sg;
        opts.maxinvarlevel = 999;
        opts.tc_level = 0;
    }
    nauty_to_sg(g, &sg, m, n);
    sparsenauty(&sg, lab, ptn, orbits, &opts, &stats, &canon);
    sg_to_nauty(&canon, canong, m, &m);
    *group_size1 = stats.grpsize1;
    *group_size2 = stats.grpsize2;
    SG_FREE(sg);
    SG_FREE(canon);
}

/*
 * Sparse benchmark: wraps caller-owned CSR arrays without copying them, and
 * reuses one canonical output graph across calls, as SparseCanonautManager
 * reuses its buffers. Single-threaded use only.
 */
void c_nauty_sparse_canonize(
    size_t *v, int *d, int *e, int n, size_t nde,
    int *lab, int *ptn, int *orbits
) {
    static SG_DECL(canon);
    DEFAULTOPTIONS_SPARSEGRAPH(opts);
    opts.getcanon = TRUE;
    statsblk stats;
    sparsegraph sg;
    SG_INIT(sg);
    sg.nv = n;
    sg.nde = nde;
    sg.v = v;
    sg.vlen = n;
    sg.d = d;
    sg.dlen = n;
    sg.e = e;
    sg.elen = nde;
    sparsenauty(&sg, lab, ptn, orbits, &opts, &stats, &canon);
}
